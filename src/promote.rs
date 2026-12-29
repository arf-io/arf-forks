//! Promote one line into the next: the merge commit and the version tag of a pull request that
//! passed its checks, made under the given identity and pushed in one atomic push. Everything
//! that is decided is decided here; the CI job passes facts in.

use crate::compose::day;
use crate::config::Identity;
use crate::error::{Error, Result};
use crate::git::{utf8_lines, Git, NewCommit};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// A promotion that is allowed.
struct Pair {
    into: &'static str,
    from: &'static str,
    /// Whether its version is a release candidate.
    candidate: bool,
}

const PAIRS: [Pair; 2] = [
    Pair {
        into: "integration",
        from: "development",
        candidate: true,
    },
    Pair {
        into: "main",
        from: "integration",
        candidate: false,
    },
];

pub struct Request {
    pub into: String,
    pub head: String,
    pub head_name: String,
    pub expect_base: String,
    pub push_to: String,
    pub identity: String,
    pub tag_scheme: Option<String>,
    /// `YYYY-MM-DD`; the local day of the merge commit when not given.
    pub date: Option<String>,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
pub struct Promoted {
    pub into: String,
    pub head_name: String,
    pub base: String,
    pub head: String,
    pub merge_commit: String,
    pub tag: String,
    pub pushed: bool,
}

impl Promoted {
    /// One fact a line.
    pub fn text(&self) -> String {
        format!(
            "line: {}\nmerge commit: {}\nfirst parent: {}\nsecond parent: {}\ntag: {}\n{}\n",
            self.into,
            self.merge_commit,
            self.base,
            self.head,
            self.tag,
            if self.pushed {
                "pushed"
            } else {
                "dry run: nothing pushed"
            }
        )
    }
}

fn pair(into: &str, from: &str) -> Result<&'static Pair> {
    PAIRS
        .iter()
        .find(|p| p.into == into && p.from == from)
        .ok_or_else(|| {
            let allowed: Vec<String> = PAIRS
                .iter()
                .map(|p| format!("{} into {}", p.from, p.into))
                .collect();
            Error::Usage(format!(
                "{from} into {into} is not a promotion; allowed are {}",
                allowed.join(" and ")
            ))
        })
}

/// `Name <email>`, as git will write it into a commit.
fn identity(text: &str) -> Result<Identity> {
    let wrong = || {
        Error::Usage(format!(
            "--identity has to be \"Name <email>\" that git writes as given, not {text:?}"
        ))
    };
    let (name, rest) = text.split_once(" <").ok_or_else(wrong)?;
    let email = rest.strip_suffix('>').ok_or_else(wrong)?;
    let barred = |c: char| c == '<' || c == '>' || c.is_control();
    let named = name.trim() == name && name.chars().any(char::is_alphanumeric);
    let addressed = email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && !domain.is_empty() && !domain.contains('@')
    });
    if !named || !addressed || name.contains(barred) || email.contains(barred) {
        return Err(wrong());
    }
    if email.contains(char::is_whitespace) {
        return Err(wrong());
    }
    let identity = Identity {
        name: name.to_string(),
        email: email.to_string(),
    };
    // Git drops punctuation from the ends; the commit has to have exactly what was given.
    if !identity.is(name.as_bytes(), email.as_bytes()) {
        return Err(wrong());
    }
    Ok(identity)
}

fn full_id(option: &str, value: &str) -> Result<String> {
    if value.len() != 40 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Usage(format!(
            "--{option} has to be a full 40-character commit id, not {value:?}"
        )));
    }
    Ok(value.to_ascii_lowercase())
}

/// `YYYY-MM-DD`, a day that exists, as it goes into a tag: `YYYY.MM.DD`.
fn tag_day(date: &str) -> Result<String> {
    let parsed = || {
        let shaped = date.len() == 10
            && date.bytes().enumerate().all(|(at, b)| match at {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            });
        if !shaped {
            return None;
        }
        let year: u32 = date[..4].parse().ok()?;
        let month: u32 = date[5..7].parse().ok()?;
        let day: u32 = date[8..].parse().ok()?;
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        (1..=days).contains(&day).then(|| date.replace('-', "."))
    };
    parsed().ok_or_else(|| Error::Usage(format!("--date has to be a day YYYY-MM-DD, not {date:?}")))
}

/// The day, where it was made, of a commit's date as git stores it: `1700000000 +0100`.
fn local_day(stamp: &str) -> Option<String> {
    let (seconds, zone) = stamp.split_once(' ')?;
    let seconds: i64 = seconds.parse().ok()?;
    let (sign, digits) = match zone.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, zone.strip_prefix('+')?),
    };
    let digits: i64 = digits.parse().ok()?;
    let offset = sign * (digits / 100 * 3600 + digits % 100 * 60);
    Some(day(seconds + offset))
}

/// The day's highest number of this kind plus one, the day's bare name counting as none: the
/// bare name is taken only when the day has no tag of the kind, and a gap is never filled.
fn next_tag(day: &str, candidate: bool, taken: &BTreeSet<String>) -> String {
    let version = format!("v{day}");
    let mark = if candidate { "-rc." } else { "." };
    let highest = taken
        .iter()
        .filter_map(|tag| {
            let rest = tag.strip_prefix(&version)?;
            if rest.is_empty() && !candidate {
                Some(0u64)
            } else {
                rest.strip_prefix(mark)?.parse().ok()
            }
        })
        .max();
    match highest {
        Some(number) => format!("{version}{mark}{}", number.saturating_add(1)),
        None if candidate => format!("{version}{mark}1"),
        None => version,
    }
}

/// Whether git's configuration would make another address of `url`: `url.*.pushInsteadOf` for
/// the push alone, `url.*.insteadOf` for every use, or a remote that is named like the address
/// and has its own. What is checked has to be what is written.
fn rewritten(git: &Git, url: &str) -> Result<bool> {
    let pattern = r"^(url\..*\.(push)?insteadof|remote\..*\.(push)?url)$";
    let out = git.run(&["config", "-z", "--get-regexp", pattern], &[], None)?;
    match out.status.code() {
        // A record is the key, a newline and the value.
        Some(0) => Ok(out.stdout.split(|&b| b == 0).any(|record| {
            let mut parts = record.splitn(2, |&b| b == b'\n');
            let (key, value) = (parts.next().unwrap_or(b""), parts.next());
            match key.strip_prefix(b"remote.") {
                Some(rest) => {
                    let name = rest.rsplitn(2, |&b| b == b'.').nth(1);
                    name == Some(url.as_bytes())
                }
                // git rewrites what begins with the value.
                None => value.is_some_and(|prefix| url.as_bytes().starts_with(prefix)),
            }
        })),
        Some(1) => Ok(false),
        _ => Err(Error::Other(format!(
            "cannot read git's configuration: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

/// What the remote has of the line, of the branch and of tags.
struct There {
    line: Option<String>,
    branch: Option<String>,
    /// Name to object.
    tags: BTreeMap<String, String>,
}

fn look(git: &Git, url: &str, line_ref: &str, branch_ref: &str) -> Result<There> {
    let out = git.reach(
        &[
            "ls-remote",
            "--refs",
            "--end-of-options",
            url,
            line_ref,
            branch_ref,
            "refs/tags/*",
        ],
        None,
    )?;
    if !out.status.success() {
        return Err(Error::Remote(format!(
            "cannot read {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let mut there = There {
        line: None,
        branch: None,
        tags: BTreeMap::new(),
    };
    for line in utf8_lines(&out.stdout) {
        let Some((id, name)) = line.split_once('\t') else {
            continue;
        };
        // A pattern also matches refs that only end like this.
        if name == line_ref {
            there.line = Some(id.to_string());
        } else if name == branch_ref {
            there.branch = Some(id.to_string());
        } else if let Some(tag) = name.strip_prefix("refs/tags/") {
            there.tags.insert(tag.to_string(), id.to_string());
        }
    }
    Ok(there)
}

fn branch_moved(request: &Request, expected: &str, now: &str) -> Error {
    let Request {
        head_name, push_to, ..
    } = request;
    Error::Remote(format!(
        "the branch {head_name} moved on {push_to}: expected {expected}, it is {now}"
    ))
}

/// A push that failed here may have arrived all the same, because the answer can be lost on the
/// way back: ask the remote. `Ok` when the line and the tag are both at the merge commit.
fn arrived(
    git: &Git,
    url: &str,
    line_ref: &str,
    branch_ref: &str,
    promoted: &Promoted,
    why: &str,
) -> Result<()> {
    let Promoted {
        merge_commit, tag, ..
    } = promoted;
    let unknown = |found: &str| {
        Error::Remote(format!(
            "outcome unknown: the push to {url} failed ({why}) and {found}; look there for the \
             commit {merge_commit} and the tag {tag}"
        ))
    };
    let there = look(git, url, line_ref, branch_ref)
        .map_err(|e| unknown(&format!("the remote cannot be listed ({e})")))?;
    let line = there.line.as_ref() == Some(merge_commit);
    match (line, there.tags.get(tag) == Some(merge_commit)) {
        (true, true) => Ok(()),
        (false, false) => Err(Error::Remote(format!("the push was refused: {why}"))),
        // The push is atomic, so it arrived and one of the two has been changed since.
        _ => Err(unknown("only one of the line and the tag is at the commit")),
    }
}

/// Bring the objects of two branches. No ref here is written, and no tag is followed.
fn fetch(git: &Git, url: &str, line_ref: &str, branch_ref: &str) -> Result<()> {
    let out = git.reach(
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-prune",
            "--no-prune-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--end-of-options",
            url,
            line_ref,
            branch_ref,
        ],
        None,
    )?;
    if !out.status.success() {
        return Err(Error::Remote(format!(
            "git fetch from {url} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

/// The tree of the merge of `head` into `base`, made without a work tree.
fn merged_tree(git: &Git, base: &str, head: &str) -> Result<String> {
    let out = git.run(
        &[
            &format!("--attr-source={base}"),
            "merge-tree",
            "--write-tree",
            "--no-messages",
            "--name-only",
            "-z",
            base,
            head,
        ],
        &[],
        None,
    )?;
    let mut records = out
        .stdout
        .split(|&b| b == 0)
        .filter(|r| !r.is_empty())
        .map(|r| String::from_utf8_lossy(r).into_owned());
    let failed = || {
        Error::Other(format!(
            "git merge-tree of {base} and {head} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    };
    match out.status.code() {
        Some(0) => records.next().ok_or_else(failed),
        Some(1) => {
            let files: Vec<String> = records.skip(1).collect();
            Err(Error::MergeConflict(format!(
                "merging {head} into {base} conflicts in: {}",
                files.join(", ")
            )))
        }
        _ => Err(failed()),
    }
}

pub fn promote(git: &Git, request: &Request) -> Result<Promoted> {
    // The address goes into sentences, and so does what git says about it.
    checked(git, request).map_err(|e| e.map_message(|said| hide(said, &request.push_to)))
}

/// `said` without the userinfo of `url` (`https://user:token@host/...`): git gets the address
/// as it is, nobody else.
fn hide(said: &str, url: &str) -> String {
    let userinfo = url.split_once("://").and_then(|(_, rest)| {
        let authority = rest.split(['/', '?', '#']).next()?;
        authority.rsplit_once('@').map(|(info, _)| info)
    });
    let Some(userinfo) = userinfo.filter(|info| !info.is_empty()) else {
        return said.to_string();
    };
    let (user, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
    let mut said = said.replace(&format!("{userinfo}@"), "***@");
    if !user.is_empty() {
        said = said.replace(&format!("{user}@"), "***@");
    }
    // Alone as well, but not a short user name such as `git`, which is a word of its own.
    if !password.is_empty() {
        said = said.replace(password, "***");
    }
    if user.len() >= 8 {
        said = said.replace(user, "***");
    }
    said
}

fn checked(git: &Git, request: &Request) -> Result<Promoted> {
    let Request {
        into,
        head_name,
        push_to: url,
        ..
    } = request;
    let pair = pair(into, head_name)?;
    let identity = identity(&request.identity)?;
    let head = full_id("head", &request.head)?;
    let base = full_id("expect-base", &request.expect_base)?;
    let date = request.date.as_deref().map(tag_day).transpose()?;
    if let Some(scheme) = request.tag_scheme.as_deref().filter(|s| *s != "date") {
        return Err(Error::Usage(format!(
            "--tag-scheme can only be date, not {scheme:?}"
        )));
    }
    if git.lines(&["remote"])?.iter().any(|name| name == url) {
        return Err(Error::Usage(format!(
            "--push-to {url} names a remote of this checkout; give its URL or path"
        )));
    }

    if rewritten(git, url)? {
        return Err(Error::Usage(format!(
            "git's configuration rewrites --push-to {url} (url.*.insteadOf, url.*.pushInsteadOf \
             or a remote of that name); give the address it stands for, or remove the setting"
        )));
    }

    let line_ref = format!("refs/heads/{into}");
    let branch_ref = format!("refs/heads/{head_name}");
    let there = look(git, url, &line_ref, &branch_ref)?;
    let line = there.line.ok_or_else(|| {
        Error::Remote(format!(
            "there is no line {into} on {url}, and promote does not create one"
        ))
    })?;
    let branch = there
        .branch
        .ok_or_else(|| Error::Remote(format!("there is no branch {head_name} on {url}")))?;
    if line != base {
        return Err(Error::Remote(format!(
            "the line {into} moved on {url}: expected {base}, it is {line}"
        )));
    }
    if branch != head {
        return Err(branch_moved(request, &head, &branch));
    }
    fetch(git, url, &line_ref, &branch_ref)?;
    for commit in [&base, &head] {
        if git.commit_id(commit)?.is_none() {
            return Err(Error::Remote(format!(
                "{commit} was not fetched from {url}; it moved meanwhile"
            )));
        }
    }
    if let Some(cut) = git.shallow_cut(&[base.clone(), head.clone()])? {
        return Err(Error::Usage(format!(
            "this repository is shallow and the history to merge ends at {cut}; \
             git fetch --unshallow"
        )));
    }
    if git.is_ancestor(&head, &base)? {
        return Err(Error::Nothing(format!(
            "{head_name} at {head} is in {into} already; there is nothing to promote"
        )));
    }

    // Neither the work tree nor anybody's settings have a say in the merge or the commit.
    let private = git.private()?;
    let tree = merged_tree(&private, &base, &head)?;
    if tree != git.tree_id(&head)? {
        return Err(Error::Unchecked(format!(
            "{into} has changes that {head_name} lacks, so the merged result was not checked"
        )));
    }
    let message = format!("Merge {head_name} into {into}\n");
    let merge_commit = private.commit_tree(&NewCommit {
        tree: &tree,
        parents: &[&base, &head],
        author_name: identity.name.as_bytes(),
        author_email: identity.email.as_bytes(),
        // Empty is now, in the local zone, whatever the environment says.
        author_date: "",
        committer_name: &identity.name,
        committer_email: &identity.email,
        committer_date: "",
        encoding: None,
        message: message.as_bytes(),
    })?;
    let date = match date {
        Some(date) => date,
        None => local_day(&private.commit(&merge_commit)?.author_date)
            .ok_or_else(|| Error::Other(format!("cannot read the date of {merge_commit}")))?
            .replace('-', "."),
    };
    let names = there.tags.into_keys().collect();
    let tag = next_tag(&date, pair.candidate, &names);
    let mut promoted = Promoted {
        into: into.clone(),
        head_name: head_name.clone(),
        base,
        head,
        merge_commit,
        tag,
        pushed: false,
    };
    if request.dry_run {
        return Ok(promoted);
    }

    // Once more, as late as it can be: the branch may have been taken back since the first
    // look. This narrows the window and cannot close it; the push below holds the line only.
    match look(git, url, &line_ref, &branch_ref)?.branch {
        Some(now) if now == promoted.head => {}
        now => {
            let now = now.as_deref().unwrap_or("gone");
            return Err(branch_moved(request, &promoted.head, now));
        }
    }

    // The lease holds the line to the base: a plain push would give back commits that were
    // removed, or make anew a line that was deleted. The commit descends from the base, so
    // whenever the lease holds, the line only moves forward. A tag that is there by now is
    // refused as it is. No pre-push hook: the checkout's hooks path can be content of the pull
    // request, and this call holds the deploy key.
    let commit = &promoted.merge_commit;
    let lease = format!("--force-with-lease={line_ref}:{}", promoted.base);
    let args = [
        "push",
        "--atomic",
        &lease,
        "--no-verify",
        "--no-follow-tags",
        "--no-signed",
        "--no-recurse-submodules",
        "--end-of-options",
        url,
        &format!("{commit}:{line_ref}"),
        &format!("{commit}:refs/tags/{}", promoted.tag),
    ];
    let failed = match git.reach(&args, None) {
        Ok(out) if out.status.success() => None,
        // A hook may say why on either stream.
        Ok(out) => Some(
            String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
                .trim()
                .to_string(),
        ),
        Err(Error::Remote(why)) => Some(why),
        Err(other) => return Err(other),
    };
    if let Some(why) = failed {
        arrived(git, url, &line_ref, &branch_ref, &promoted, &why)?;
    }
    promoted.pushed = true;
    Ok(promoted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(tags: &[&str]) -> BTreeSet<String> {
        tags.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_tag_after_the_highest_of_the_day() {
        let day = "2026.03.04";
        assert_eq!(next_tag(day, false, &taken(&[])), "v2026.03.04");
        let used = taken(&["v2026.03.04"]);
        assert_eq!(next_tag(day, false, &used), "v2026.03.04.1");
        let used = taken(&["v2026.03.04", "v2026.03.04.1", "v2026.03.04.3"]);
        // A gap is not filled: versions only go up.
        assert_eq!(next_tag(day, false, &used), "v2026.03.04.4");
        assert_eq!(next_tag(day, true, &used), "v2026.03.04-rc.1");
        let used = taken(&["v2026.03.04.1"]);
        assert_eq!(next_tag(day, false, &used), "v2026.03.04.2");
        let used = taken(&["v2026.03.04-rc.3"]);
        assert_eq!(next_tag(day, true, &used), "v2026.03.04-rc.4");
        // By number, not by name, and only the day's own numbers.
        let used = taken(&[
            "v2026.03.04.9",
            "v2026.03.04.10",
            "v2026.03.05.20",
            "v2026.03.04.x",
            "v2026.03.04.1.30",
        ]);
        assert_eq!(next_tag(day, false, &used), "v2026.03.04.11");
        let used = taken(&["v2026.03.04-rc.1", "v2026.03.04-rc.2"]);
        assert_eq!(next_tag(day, true, &used), "v2026.03.04-rc.3");
        assert_eq!(next_tag(day, false, &used), "v2026.03.04");
    }

    #[test]
    fn the_userinfo_of_an_address_is_hidden() {
        let url = "https://someone:t0ken@host/x.git";
        assert_eq!(
            hide(&format!("{url}: t0ken, someone@host"), url),
            "https://***@host/x.git: ***, ***@host"
        );
        // A token in the place of the user.
        let url = "https://0123456789abcdef@host/x.git";
        assert_eq!(hide("bad 0123456789abcdef", url), "bad ***");
        assert_eq!(
            hide("git says ssh://git@host", "ssh://git@host/x"),
            "git says ssh://***@host"
        );
        for url in ["/srv/a@b/x.git", "git@host:x.git", "https://host/a@b"] {
            assert_eq!(hide(url, url), url);
        }
    }

    #[test]
    fn identities() {
        let good = identity("Damien Example <dc@example.org>").unwrap();
        assert_eq!(good.name, "Damien Example");
        assert_eq!(good.email, "dc@example.org");
        for bad in [
            "Name<a@b>",
            "Name  <a@b>",
            "Name <a@>",
            "Name <@b>",
            "Name <a@b@c>",
            "Name <a b@c>",
            ", <a@b>",
            "Name <a@b.>",
        ] {
            assert_eq!(identity(bad).unwrap_err().exit_code(), 2, "{bad}");
        }
    }

    #[test]
    fn days_that_exist() {
        assert_eq!(tag_day("2028-02-29").unwrap(), "2028.02.29");
        assert_eq!(tag_day("2000-02-29").unwrap(), "2000.02.29");
        assert_eq!(tag_day("2026-12-31").unwrap(), "2026.12.31");
        for bad in [
            "2100-02-29",
            "2026-04-31",
            "2026-00-10",
            "2026-01-00",
            "2026/01/01",
            "2026-1-01",
            "+026-01-01",
        ] {
            assert!(tag_day(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_day_of_a_date_in_its_own_zone() {
        // 2023-11-14 22:13:20 UTC.
        assert_eq!(local_day("1700000000 +0000").unwrap(), "2023-11-14");
        assert_eq!(local_day("1700000000 +0200").unwrap(), "2023-11-15");
        assert_eq!(local_day("1700000000 -2300").unwrap(), "2023-11-13");
        assert_eq!(local_day("1700000000"), None);
        assert_eq!(local_day("1700000000 0100"), None);
    }

    #[test]
    fn commit_ids_are_full() {
        let id = "A".repeat(40);
        assert_eq!(full_id("head", &id).unwrap(), "a".repeat(40));
        for bad in ["a".repeat(39), "a".repeat(41), "g".repeat(40)] {
            assert!(full_id("head", &bad).is_err());
        }
    }
}
