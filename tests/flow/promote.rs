//! `promote`: the merge commit and the version tag of a pull request that passed its checks.

use crate::fixture::{commit, git_in, text, Fixture, Run};
use serde_json::Value;
use std::path::PathBuf;

const IDENTITY: &str = "Promote Bot <bot@example.org>";
const DAY: &str = "2026-03-04";
const RC1: &str = "refs/tags/v2026.03.04-rc.1";

/// The fixture's remote with the three lines, `development` one commit ahead, and a checkout
/// as a CI job has it: no remote, no settings of a fork, only a branch and a tag of its own.
struct Lines {
    f: Fixture,
    ci: PathBuf,
}

fn lines() -> Lines {
    let f = Fixture::new();
    f.git(&[
        "push",
        "-q",
        "origin",
        "main:refs/heads/integration",
        "main:refs/heads/development",
    ]);
    git_in(&f.root, &["init", "-q", "-b", "own", "ci"]);
    let ci = f.root.join("ci");
    commit(&ci, &[("own.txt", "own\n")], "Own");
    git_in(&ci, &["tag", "own-tag"]);
    let l = Lines { f, ci };
    l.advance("development", &[("feature.txt", "one\n")]);
    l
}

impl Lines {
    fn url(&self) -> &str {
        self.f.remote.to_str().unwrap()
    }

    /// The commit a ref of the remote is at.
    fn at(&self, name: &str) -> String {
        git_in(&self.f.remote, &["rev-parse", name])
    }

    /// One more commit on a branch of the remote.
    fn advance(&self, branch: &str, files: &[(&str, &str)]) -> String {
        self.f.git(&["fetch", "-q", "origin", branch]);
        self.f.git(&["checkout", "-q", "--detach", "FETCH_HEAD"]);
        let id = commit(&self.f.fork, files, "Work");
        self.f
            .git(&["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")]);
        id
    }

    /// The arguments that promote `from` into `into` as the remote has them now.
    fn args(&self, into: &str, from: &str) -> Vec<String> {
        [
            "promote",
            "--into",
            into,
            "--head",
            &self.at(from),
            "--head-name",
            from,
            "--expect-base",
            &self.at(into),
            "--push-to",
            self.url(),
            "--identity",
            IDENTITY,
            "--date",
            DAY,
        ]
        .map(String::from)
        .to_vec()
    }

    fn run(&self, args: &[String]) -> Run {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.f.arf_in(&self.ci, &args)
    }

    fn ok(&self, args: &[String]) -> Run {
        let run = self.run(args);
        assert_eq!(run.code, 0, "{args:?}\n{}{}", run.out, run.err);
        run
    }

    /// Promote and return the JSON answer.
    fn promoted(&self, into: &str, from: &str) -> Value {
        let mut args = self.args(into, from);
        args.push("--json".into());
        serde_json::from_str(&self.ok(&args).out).unwrap()
    }

    /// Every ref of the remote, and the branches and tags of the checkout.
    fn everything(&self) -> (String, String) {
        (self.f.remote_refs(), own(&self.ci))
    }

    /// Refused with `code`, saying `said`, and nothing anywhere is different.
    fn refused(&self, code: i32, said: &str, args: &[String]) -> Run {
        let before = self.everything();
        let run = self.run(args);
        assert_eq!(run.code, code, "{args:?}\n{}{}", run.out, run.err);
        assert!(run.err.contains(said), "{said:?} not in: {}", run.err);
        assert_eq!(self.everything(), before);
        run
    }
}

/// The branches, tags and refs of this program in the checkout at `dir`.
fn own(dir: &std::path::Path) -> String {
    git_in(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/tags",
            "refs/arf",
        ],
    )
}

/// `args` with the value of `option` replaced.
fn with(mut args: Vec<String>, option: &str, value: &str) -> Vec<String> {
    let at = args.iter().position(|a| a == option).expect("the option");
    args[at + 1] = value.into();
    args
}

/// What the remote has after `before` with `changed` set, in `for-each-ref`'s order.
fn refs_with(before: &str, changed: &[(&str, &str)]) -> String {
    let mut refs: std::collections::BTreeMap<&str, &str> =
        before.lines().filter_map(|l| l.split_once(' ')).collect();
    refs.extend(changed.iter().copied());
    refs.iter()
        .map(|(name, id)| format!("{name} {id}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The merge commit is what was asked for, and it and the tag are all that is new.
fn assert_merge(l: &Lines, before: &str, answer: &Value, into: &str, from: &str, tag: &str) {
    let m = text(&answer["merge_commit"]);
    let base = text(&answer["base"]);
    let head = text(&answer["head"]);
    assert_eq!(answer["tag"], tag);
    assert_eq!(answer["pushed"], true);
    let line = format!("refs/heads/{into}");
    let tag = format!("refs/tags/{tag}");
    assert_eq!(
        l.f.remote_refs(),
        refs_with(before, &[(&line, m), (&tag, m)])
    );
    let show = |format: &str, rev: &str| {
        git_in(
            &l.f.remote,
            &["log", "-1", &format!("--format={format}"), rev],
        )
    };
    assert_eq!(show("%P", m), format!("{base} {head}"));
    assert_eq!(show("%T", m), show("%T", head));
    assert_eq!(show("%an <%ae>", m), IDENTITY);
    assert_eq!(show("%cn <%ce>", m), IDENTITY);
    assert_eq!(show("%B", m), format!("Merge {from} into {into}"));
    // Now, whatever dates the environment names.
    assert!(show("%ct", m).parse::<i64>().unwrap() > 1_700_000_000);
    assert_eq!(show("%at", m), show("%ct", m));
    // A lightweight tag.
    assert_eq!(git_in(&l.f.remote, &["cat-file", "-t", &tag]), "commit");
}

#[test]
fn development_into_integration_makes_a_merge_commit_and_the_first_rc_tag() {
    let l = lines();
    let before = l.f.remote_refs();
    let (base, head) = (l.at("integration"), l.at("development"));
    let own = l.everything().1;
    let answer = l.promoted("integration", "development");
    assert_eq!(answer["into"], "integration");
    assert_eq!(answer["head_name"], "development");
    assert_eq!(answer["base"], base.as_str());
    assert_eq!(answer["head"], head.as_str());
    assert_merge(
        &l,
        &before,
        &answer,
        "integration",
        "development",
        "v2026.03.04-rc.1",
    );
    assert_eq!(l.everything().1, own);
}

#[test]
fn integration_into_main_tags_the_version_of_the_day() {
    let l = lines();
    l.promoted("integration", "development");
    let before = l.f.remote_refs();
    let answer = l.promoted("main", "integration");
    assert_merge(&l, &before, &answer, "main", "integration", "v2026.03.04");
}

#[test]
fn a_second_promotion_on_the_same_day_takes_the_next_number() {
    let l = lines();
    assert_eq!(
        l.promoted("integration", "development")["tag"],
        "v2026.03.04-rc.1"
    );
    assert_eq!(l.promoted("main", "integration")["tag"], "v2026.03.04");
    l.advance("development", &[("feature.txt", "two\n")]);
    assert_eq!(
        l.promoted("integration", "development")["tag"],
        "v2026.03.04-rc.2"
    );
    assert_eq!(l.promoted("main", "integration")["tag"], "v2026.03.04.1");
}

#[test]
fn a_head_that_could_be_fast_forwarded_still_gets_a_merge_commit() {
    let l = lines();
    let (base, head) = (l.at("integration"), l.at("development"));
    git_in(&l.f.remote, &["merge-base", "--is-ancestor", &base, &head]);
    let m = l.promoted("integration", "development")["merge_commit"].clone();
    assert_ne!(m, head.as_str());
    assert_eq!(l.at("integration"), text(&m));
    assert_eq!(l.at("integration^1"), base);
    assert_eq!(l.at("integration^2"), head);
}

#[test]
fn without_a_date_the_tag_is_the_local_day_of_the_merge_commit() {
    // Fourteen hours east and twelve west of UTC, without a time zone database. The local day
    // is another than the day in UTC from 10:00 UTC in the first and until 12:00 UTC in the
    // second, so at every hour one of the two tells them apart.
    for (zone, offset) in [("AAA-14", "+1400"), ("AAA+12", "-1200")] {
        let l = lines();
        let mut args = l.args("integration", "development");
        args.truncate(args.len() - 2);
        args.push("--json".into());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let run = l.f.arf_env(&[("TZ", Some(zone))], &args);
        assert_eq!(run.code, 0, "{}{}", run.out, run.err);
        let answer: Value = serde_json::from_str(&run.out).unwrap();
        let m = text(&answer["merge_commit"]);
        let date = |format: &str| l.f.git(&["log", "-1", "--format=%cd", format, m]);
        assert!(date("--date=raw").ends_with(offset), "{zone}");
        assert_eq!(
            text(&answer["tag"]),
            format!("v{}-rc.1", date("--date=format:%Y.%m.%d")),
            "{zone}"
        );
    }
}

#[test]
fn the_plain_answer_has_one_fact_a_line() {
    let l = lines();
    let (base, head) = (l.at("integration"), l.at("development"));
    let run = l.ok(&l.args("integration", "development"));
    let m = l.at("integration");
    assert_eq!(
        run.out,
        format!(
            "line: integration\nmerge commit: {m}\nfirst parent: {base}\n\
             second parent: {head}\ntag: v2026.03.04-rc.1\npushed\n"
        )
    );
}

#[test]
fn a_dry_run_makes_the_commit_and_pushes_nothing() {
    let l = lines();
    let before = l.everything();
    let mut args = l.args("integration", "development");
    args.extend(["--dry-run", "--tag-scheme", "date"].map(String::from));
    let run = l.ok(&args);
    assert!(run
        .out
        .ends_with("tag: v2026.03.04-rc.1\ndry run: nothing pushed\n"));
    let m = run
        .out
        .lines()
        .find_map(|l| l.strip_prefix("merge commit: "))
        .expect("the commit");
    assert_eq!(git_in(&l.ci, &["cat-file", "-t", m]), "commit");
    args.push("--json".into());
    let answer: Value = serde_json::from_str(&l.ok(&args).out).unwrap();
    assert_eq!(answer["pushed"], false);
    assert_eq!(l.everything(), before);
}

#[test]
fn a_tag_of_the_day_that_is_elsewhere_stays_and_the_next_name_is_taken() {
    let l = lines();
    let elsewhere = l.at("main^");
    for name in [RC1, "refs/tags/v2026.03.04"] {
        git_in(&l.f.remote, &["update-ref", name, &elsewhere]);
    }
    assert_eq!(
        l.promoted("integration", "development")["tag"],
        "v2026.03.04-rc.2"
    );
    assert_eq!(l.promoted("main", "integration")["tag"], "v2026.03.04.1");
    assert_eq!(l.at(RC1), elsewhere);
    assert_eq!(l.at("refs/tags/v2026.03.04"), elsewhere);
}

/// Every setting that could make git push, fetch or prune more than it is told to.
#[test]
fn an_unhelpful_git_configuration_changes_nothing_about_a_promotion() {
    let l = lines();
    l.f.git(&["tag", "-a", "-m", "mine", "mine", "origin/development"]);
    let own = || {
        l.f.git(&[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/tags",
        ])
    };
    let (before, mine) = (l.f.remote_refs(), own());
    let mut args = l.args("integration", "development");
    args.push("--json".into());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = l.f.arf_hostile(&args);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    let answer: Value = serde_json::from_str(&run.out).unwrap();
    assert_merge(
        &l,
        &before,
        &answer,
        "integration",
        "development",
        "v2026.03.04-rc.1",
    );
    assert_eq!(own(), mine);
}

#[test]
fn only_development_into_integration_and_integration_into_main() {
    let l = lines();
    l.f.git(&["push", "-q", "origin", "patches"]);
    for (into, from) in [
        ("main", "development"),
        ("main", "patches"),
        ("integration", "main"),
        ("integration", "patches"),
        ("development", "integration"),
        ("patches", "development"),
    ] {
        l.refused(2, "is not a promotion", &l.args(into, from));
    }
}

#[test]
fn a_line_that_moved_is_refused() {
    let l = lines();
    let args = l.args("integration", "development");
    let expected = l.at("integration");
    let now = l.advance("integration", &[("other.txt", "other\n")]);
    let run = l.refused(7, "the line integration moved", &args);
    assert!(run.err.contains(&expected) && run.err.contains(&now));
}

#[test]
fn a_head_that_moved_is_refused() {
    let l = lines();
    let args = l.args("integration", "development");
    let checked = l.at("development");
    let now = l.advance("development", &[("feature.txt", "two\n")]);
    let run = l.refused(7, "the branch development moved", &args);
    assert!(run.err.contains(&checked) && run.err.contains(&now));
}

#[test]
fn a_line_or_a_branch_that_the_remote_lacks_is_refused() {
    let l = lines();
    let args = l.args("integration", "development");
    let development = l.at("development");
    git_in(&l.f.remote, &["update-ref", "-d", "refs/heads/development"]);
    l.refused(7, "no branch development", &args);
    git_in(
        &l.f.remote,
        &["update-ref", "refs/heads/development", &development],
    );
    git_in(&l.f.remote, &["update-ref", "-d", "refs/heads/integration"]);
    l.refused(7, "no line integration", &args);
}

#[test]
fn an_address_that_cannot_be_read_is_refused() {
    let l = lines();
    let nowhere = l.f.root.join("nowhere.git");
    let args = with(
        l.args("integration", "development"),
        "--push-to",
        nowhere.to_str().unwrap(),
    );
    l.refused(7, "cannot read", &args);
}

#[test]
fn a_configured_remote_is_not_an_address() {
    let l = lines();
    let args = with(l.args("integration", "development"), "--push-to", "origin");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let before = (l.f.remote_refs(), own(&l.f.fork));
    let run = l.f.exits(2, &args);
    assert!(run.err.contains("names a remote"), "{}", run.err);
    assert_eq!((l.f.remote_refs(), own(&l.f.fork)), before);
}

/// The checks would read one repository and the push would go to another.
#[test]
fn a_setting_that_would_send_the_push_elsewhere_is_refused() {
    let l = lines();
    // A copy, so that a push that goes there would succeed there.
    git_in(
        &l.f.root,
        &["clone", "-q", "--bare", "remote.git", "elsewhere.git"],
    );
    let elsewhere = l.f.root.join("elsewhere.git");
    let refs = || git_in(&elsewhere, &["for-each-ref"]);
    let (there, here) = (refs(), l.f.remote_refs());
    let args = l.args("integration", "development");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let config = l.f.root.join("global-config");
    let other = elsewhere.to_str().unwrap();
    for setting in [
        format!("[url \"{other}\"]\n pushInsteadOf = {}\n", l.url()),
        format!("[url \"{other}\"]\n insteadOf = {}\n", l.url()),
        // A prefix is enough for git.
        format!(
            "[url \"{other}\"]\n pushInsteadOf = {}\n",
            &l.url()[..l.url().len() - 4]
        ),
        format!("[remote \"{}\"]\n pushurl = {other}\n", l.url()),
    ] {
        std::fs::write(&config, &setting).unwrap();
        let env = [("GIT_CONFIG_GLOBAL", config.to_str())];
        let run = l.f.arf_env(&env, &args);
        assert_eq!(run.code, 2, "{setting}\n{}{}", run.out, run.err);
        assert_eq!(refs(), there, "{setting}");
        assert_eq!(l.f.remote_refs(), here, "{setting}");
    }
}

/// A hooks path in the checkout can be content of the pull request, and the push holds the
/// deploy key.
#[test]
fn the_push_does_not_run_the_checkouts_pre_push_hook() {
    use std::os::unix::fs::PermissionsExt;
    let l = lines();
    let hooks = l.ci.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let marker = l.f.root.join("hook-ran");
    let hook = hooks.join("pre-push");
    std::fs::write(&hook, format!("#!/bin/sh\n: > '{}'\n", marker.display())).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    l.ok(&l.args("integration", "development"));
    assert!(!marker.exists(), "the pre-push hook ran");
}

#[test]
fn a_head_that_is_already_in_the_line_is_refused() {
    let l = lines();
    l.promoted("integration", "development");
    l.refused(
        4,
        "nothing to promote",
        &l.args("integration", "development"),
    );
}

#[test]
fn a_merge_that_is_not_the_tree_of_the_head_is_refused() {
    let l = lines();
    l.advance("integration", &[("hotfix.txt", "only here\n")]);
    l.refused(6, "not checked", &l.args("integration", "development"));
}

#[test]
fn a_merge_that_conflicts_is_refused() {
    let l = lines();
    l.advance("integration", &[("src/b.txt", "integration's\n")]);
    l.advance("development", &[("src/b.txt", "development's\n")]);
    let run = l.refused(3, "conflicts", &l.args("integration", "development"));
    assert!(run.err.contains("src/b.txt"), "{}", run.err);
}

#[test]
fn an_abbreviated_commit_id_is_refused() {
    let l = lines();
    let args = l.args("integration", "development");
    for (option, rev) in [("--head", "development"), ("--expect-base", "integration")] {
        let short = l.at(rev)[..12].to_string();
        for value in [short.as_str(), rev] {
            l.refused(2, "full 40", &with(args.clone(), option, value));
        }
    }
}

#[test]
fn an_identity_that_git_could_not_write_as_given_is_refused() {
    let l = lines();
    let args = l.args("integration", "development");
    for identity in [
        "",
        "Bot",
        "bot@example.org",
        "<bot@example.org>",
        " <bot@example.org>",
        "Bot <>",
        "Bot <bot>",
        "Bot <bot@@example.org>",
        "Bot <bot @example.org>",
        "Bot <<bot@example.org>>",
        "Bot <bot@example.org> more",
        "B<o>t <bot@example.org>",
        "Bot\nTwo <bot@example.org>",
        "Example Inc. <bot@example.org>",
    ] {
        l.refused(2, "--identity", &with(args.clone(), "--identity", identity));
    }
}

#[test]
fn an_unknown_date_or_tag_scheme_is_refused() {
    let l = lines();
    let args = l.args("integration", "development");
    for date in ["2026-02-29", "2026-13-01", "26-03-04", "1700000000"] {
        l.refused(2, "--date", &with(args.clone(), "--date", date));
    }
    let mut scheme = args;
    scheme.extend(["--tag-scheme", "semver"].map(String::from));
    l.refused(2, "--tag-scheme", &scheme);
}

/// A history that is cut could hide that the head is in the line already.
#[test]
fn a_shallow_checkout_is_refused() {
    let l = lines();
    let url = format!("file://{}", l.f.remote.display());
    git_in(
        &l.f.root,
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            "--branch",
            "integration",
            &url,
            "shallow",
        ],
    );
    let args = l.args("integration", "development");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let shallow = l.f.root.join("shallow");
    let before = (l.f.remote_refs(), own(&shallow));
    let run = l.f.arf_in(&shallow, &args);
    assert_eq!(run.code, 2, "{}{}", run.out, run.err);
    assert!(run.err.contains("--unshallow"), "{}", run.err);
    assert_eq!((l.f.remote_refs(), own(&shallow)), before);
}

#[test]
fn a_remote_whose_hook_refuses_gets_neither_the_line_nor_the_tag() {
    use std::os::unix::fs::PermissionsExt;
    let l = lines();
    let hook = l.f.remote.join("hooks/pre-receive");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho 'not today' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = l.refused(
        7,
        "the push was refused",
        &l.args("integration", "development"),
    );
    assert!(run.err.contains("not today"), "{}", run.err);
}

#[test]
fn the_push_is_atomic_never_forced_and_names_only_the_line_and_the_new_tag() {
    let l = lines();
    let base = l.at("integration");
    let log = l.f.root.join("pushes");
    let script = format!(
        "case \" $* \" in *\" push \"*) echo \"$*\" >> '{}';; esac",
        log.display()
    );
    let args = l.args("integration", "development");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = l.f.arf_shim(&script, &args);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    let m = l.at("integration");
    let pushes = std::fs::read_to_string(&log).unwrap();
    assert_eq!(pushes.lines().count(), 1, "{pushes}");
    let push = pushes.trim_end();
    assert!(push.contains(" --atomic "), "{push}");
    // The one lease: the line has to be at the base still. The commit descends from the base,
    // so nothing is forced by it.
    let lease = format!("--force-with-lease=refs/heads/integration:{base}");
    assert_eq!(push.split(' ').filter(|w| *w == lease).count(), 1, "{push}");
    for word in push.split(' ').filter(|w| *w != lease) {
        assert!(
            !word.starts_with('+')
                && !word.starts_with("--force")
                && !["-f", "--mirror", "--delete", "--tags", "--all", "--prune"].contains(&word),
            "{push}"
        );
    }
    let end = format!(
        " --end-of-options {} {m}:refs/heads/integration {m}:{RC1}",
        l.url()
    );
    assert!(push.ends_with(&end), "{push}");
}

/// Something else happens on the remote after it was looked at and just before the push.
fn meanwhile(l: &Lines, update: &str) -> Run {
    let script = format!(
        "case \" $* \" in *\" push \"*) [ -e \"$once\" ] || {{ : > \"$once\"; \
         \"$real\" -C '{}' update-ref {update}; }};; esac",
        l.f.remote.display()
    );
    let args = l.args("integration", "development");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    l.f.arf_shim(&script, &args)
}

#[test]
fn a_line_that_moves_before_the_push_gets_neither_the_merge_nor_the_tag() {
    let l = lines();
    l.f.git(&["push", "-q", "origin", "patches:refs/heads/other"]);
    let other = l.at("other");
    let (before, mine) = (l.f.remote_refs(), own(&l.f.fork));
    let run = meanwhile(&l, &format!("refs/heads/integration {other}"));
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert_eq!(
        l.f.remote_refs(),
        refs_with(&before, &[("refs/heads/integration", &other)])
    );
    assert_eq!(own(&l.f.fork), mine);
}

#[test]
fn a_tag_that_appears_before_the_push_stays_and_the_line_does_not_move() {
    let l = lines();
    let elsewhere = l.at("main^");
    let (before, mine) = (l.f.remote_refs(), own(&l.f.fork));
    let run = meanwhile(&l, &format!("{RC1} {elsewhere}"));
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert_eq!(l.f.remote_refs(), refs_with(&before, &[(RC1, &elsewhere)]));
    assert_eq!(own(&l.f.fork), mine);
}

/// The line is changed just before the push in a way that a plain push would accept: nothing
/// but the change is on the remote afterwards, and no tag.
fn a_line_changed_to(to: impl Fn(&Lines) -> Option<String>) {
    let l = lines();
    let line = "refs/heads/integration";
    let to = to(&l);
    let (before, mine) = (l.f.remote_refs(), own(&l.f.fork));
    let run = match &to {
        Some(commit) => meanwhile(&l, &format!("{line} {commit}")),
        None => meanwhile(&l, &format!("-d {line}")),
    };
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    let expected = match &to {
        Some(commit) => refs_with(&before, &[(line, commit)]),
        None => before
            .lines()
            .filter(|l| !l.starts_with(line))
            .collect::<Vec<_>>()
            .join("\n"),
    };
    assert_eq!(l.f.remote_refs(), expected);
    assert_eq!(own(&l.f.fork), mine);
}

#[test]
fn a_line_rewound_before_the_push_does_not_get_its_commits_back() {
    a_line_changed_to(|l| Some(l.at("integration^")));
}

#[test]
fn a_line_that_reaches_the_head_before_the_push_is_left_there() {
    a_line_changed_to(|l| Some(l.at("development")));
}

#[test]
fn a_line_deleted_before_the_push_is_not_created_again() {
    a_line_changed_to(|_| None);
}

#[test]
fn a_branch_rewound_after_the_first_look_is_not_promoted() {
    let l = lines();
    let back = l.at("development^");
    let script = format!(
        "case \" $* \" in *\" fetch \"*) [ -e \"$once\" ] || {{ : > \"$once\"; \
         \"$real\" -C '{}' update-ref refs/heads/development {back}; }};; esac",
        l.f.remote.display()
    );
    let args = l.args("integration", "development");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (before, mine) = (l.f.remote_refs(), own(&l.f.fork));
    // The checkout of the fork has the head already, so the fetch misses nothing.
    let run = l.f.arf_shim(&script, &args);
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert!(run.err.contains("development moved"), "{}", run.err);
    let expected = refs_with(&before, &[("refs/heads/development", &back)]);
    assert_eq!(l.f.remote_refs(), expected);
    assert_eq!(own(&l.f.fork), mine);
}

/// The push goes through, `then` happens, and git reports a failure all the same.
fn answer_lost(l: &Lines, then: &str) -> Run {
    let script = format!(
        "case \" $* \" in *\" push \"*) \"$real\" \"$@\"; {then}\n \
         echo 'the connection was lost' >&2; exit 1;; esac"
    );
    let args = l.args("integration", "development");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    l.f.arf_shim(&script, &args)
}

#[test]
fn a_push_that_arrived_is_reported_although_git_failed() {
    let l = lines();
    let run = answer_lost(&l, ":");
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert!(run.out.ends_with("\npushed\n"), "{}", run.out);
    assert_eq!(l.at(RC1), l.at("integration"));
}

#[test]
fn a_failed_push_to_a_remote_that_cannot_be_listed_has_an_unknown_outcome() {
    let l = lines();
    let gone = format!(
        "mv '{}' '{}'",
        l.f.remote.display(),
        l.f.root.join("gone.git").display()
    );
    let run = answer_lost(&l, &gone);
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert!(run.err.contains("outcome unknown"), "{}", run.err);
    assert!(!run.err.contains("refused"), "{}", run.err);
}

#[test]
fn a_line_that_is_elsewhere_again_after_a_failed_push_has_an_unknown_outcome() {
    let l = lines();
    let other = l.at("development");
    let moved = format!(
        "\"$real\" -C '{}' update-ref refs/heads/integration {other}",
        l.f.remote.display()
    );
    let run = answer_lost(&l, &moved);
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert!(run.err.contains("outcome unknown"), "{}", run.err);
    assert!(!run.err.contains("refused"), "{}", run.err);
}

const WITH_TOKEN: &str = "https://someone:s3cret-t0ken@127.0.0.1:1/x.git";

/// Promote to an address with a credential in it. The shim stands for the server: it hands
/// git the local remote instead, and a `push` goes as `on_push` says.
fn to_a_token_url(l: &Lines, on_push: &str, more: &[&str]) -> Run {
    let script = format!(
        "push=; for a do [ \"$a\" = push ] && push=1; \
         [ \"$a\" = '{WITH_TOKEN}' ] && a='{}'; set -- \"$@\" \"$a\"; shift; done\n\
         [ -n \"$push\" ] && {{ {on_push}; }}",
        l.url()
    );
    let mut args = with(
        l.args("integration", "development"),
        "--push-to",
        WITH_TOKEN,
    );
    args.extend(more.iter().map(ToString::to_string));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    l.f.arf_shim(&script, &args)
}

fn assert_hidden(run: &Run) {
    for said in [&run.out, &run.err] {
        assert!(!said.contains("s3cret"), "{said}");
        assert!(!said.contains("someone"), "{said}");
    }
}

#[test]
fn a_credential_in_the_address_is_hidden_when_the_remote_cannot_be_read() {
    let l = lines();
    let args = with(
        l.args("integration", "development"),
        "--push-to",
        WITH_TOKEN,
    );
    let run = l.run(&args);
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert!(
        run.err.contains("https://***@127.0.0.1:1/x.git"),
        "{}",
        run.err
    );
    assert_hidden(&run);
}

#[test]
fn a_credential_in_what_git_says_of_a_refused_push_is_hidden() {
    let l = lines();
    let say = format!("echo 'denied to {WITH_TOKEN} with s3cret-t0ken' >&2; exit 1");
    let run = to_a_token_url(&l, &say, &[]);
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert!(
        run.err.contains("denied to https://***@127.0.0.1:1"),
        "{}",
        run.err
    );
    assert_hidden(&run);
}

#[test]
fn a_successful_answer_has_no_credential() {
    for more in [&[][..], &["--json"][..]] {
        let l = lines();
        let run = to_a_token_url(&l, ":", more);
        assert_eq!(run.code, 0, "{}{}", run.out, run.err);
        assert_eq!(l.at(RC1), l.at("integration"));
        assert_hidden(&run);
    }
}

#[test]
fn a_commit_that_is_gone_again_before_the_fetch_is_not_promoted() {
    let l = lines();
    let back = l.at("development^");
    let script = format!(
        "case \" $* \" in *\" fetch \"*) [ -e \"$once\" ] || {{ : > \"$once\"; \
         \"$real\" -C '{}' update-ref refs/heads/development {back}; }};; esac",
        l.f.remote.display()
    );
    let args = l.args("integration", "development");
    // The other checkout, which has not seen the head.
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    args.splice(0..0, ["-C", l.ci.to_str().unwrap()]);
    let (before, mine) = (l.f.remote_refs(), own(&l.ci));
    let run = l.f.arf_shim(&script, &args);
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert!(run.err.contains("was not fetched"), "{}", run.err);
    let expected = refs_with(&before, &[("refs/heads/development", &back)]);
    assert_eq!(l.f.remote_refs(), expected);
    assert_eq!(own(&l.ci), mine);
}

#[test]
fn names_in_configuration_do_not_override_the_identity() {
    let l = lines();
    let config = l.f.root.join("global-config");
    let names = "[user]\n name = User\n email = user@example.org\n\
                 [author]\n name = Author\n email = author@example.org\n\
                 [committer]\n name = Committer\n email = committer@example.org\n";
    std::fs::write(&config, names).unwrap();
    for (key, value) in [
        ("user.name", "Local User"),
        ("author.name", "Local Author"),
        ("committer.email", "local@example.org"),
    ] {
        l.f.git(&["config", key, value]);
    }
    let env = [
        ("GIT_CONFIG_GLOBAL", config.to_str()),
        ("GIT_AUTHOR_NAME", None),
        ("GIT_AUTHOR_EMAIL", None),
        ("GIT_COMMITTER_NAME", None),
        ("GIT_COMMITTER_EMAIL", None),
    ];
    let args = l.args("integration", "development");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = l.f.arf_env(&env, &args);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    let who = git_in(
        &l.f.remote,
        &["log", "-1", "--format=%an <%ae>|%cn <%ce>", "integration"],
    );
    assert_eq!(who, format!("{IDENTITY}|{IDENTITY}"));
}

#[test]
fn a_shallow_checkout_that_is_cut_elsewhere_promotes() {
    let l = lines();
    // A history that has nothing to do with the lines, two commits long.
    let tree = l.at("main^{tree}");
    let remote = &l.f.remote;
    let first = git_in(remote, &["commit-tree", &tree, "-m", "First"]);
    let second = git_in(
        remote,
        &["commit-tree", &tree, "-p", &first, "-m", "Second"],
    );
    git_in(remote, &["update-ref", "refs/heads/other", &second]);
    let url = format!("file://{}", l.url());
    git_in(&l.ci, &["fetch", "-q", "--depth", "1", &url, "other"]);
    let shallow = git_in(&l.ci, &["rev-parse", "--is-shallow-repository"]);
    assert_eq!(shallow, "true");
    l.ok(&l.args("integration", "development"));
    assert_eq!(l.at(RC1), l.at("integration"));
}

#[test]
fn the_work_tree_and_the_index_stay_as_they_are() {
    let l = lines();
    let ci = &l.ci;
    std::fs::write(ci.join("own.txt"), "changed\n").unwrap();
    std::fs::write(ci.join("staged.txt"), "staged\n").unwrap();
    git_in(ci, &["add", "staged.txt"]);
    std::fs::write(ci.join("loose.txt"), "loose\n").unwrap();
    let state = || {
        let status = git_in(ci, &["status", "--porcelain"]);
        let files: Vec<String> = ["own.txt", "staged.txt", "loose.txt"]
            .iter()
            .map(|name| std::fs::read_to_string(ci.join(name)).unwrap())
            .collect();
        let head = git_in(ci, &["symbolic-ref", "HEAD"]);
        // Read after `status`, which may write the index itself.
        let index = std::fs::read(ci.join(".git/index")).unwrap();
        (status, files, head, index)
    };
    let before = state();
    let args = l.args("integration", "development");
    l.ok(&args);
    assert_eq!(state(), before, "after a promotion");
    let again = l.run(&args);
    assert_eq!(again.code, 7, "{}{}", again.out, again.err);
    assert_eq!(state(), before, "after a refusal");
}

#[test]
fn a_second_run_with_the_same_arguments_is_refused_and_changes_nothing() {
    let l = lines();
    let args = l.args("integration", "development");
    l.ok(&args);
    l.refused(7, "the line integration moved", &args);
}

#[test]
fn the_merge_commit_has_the_heads_tree_the_identity_twice_and_the_base_first() {
    let l = lines();
    for (into, from) in [("integration", "development"), ("main", "integration")] {
        let (base, head) = (l.at(into), l.at(from));
        l.promoted(into, from);
        assert_eq!(
            l.at(&format!("{into}^{{tree}}")),
            l.at(&format!("{head}^{{tree}}"))
        );
        assert_eq!(l.at(&format!("{into}^1")), base);
        assert_eq!(l.at(&format!("{into}^2")), head);
        let people = git_in(
            &l.f.remote,
            &["log", "-1", "--format=%an <%ae>|%cn <%ce>", into],
        );
        assert_eq!(people, format!("{IDENTITY}|{IDENTITY}"));
    }
}

/// One refusal of each exit code, one after the other on the same repositories.
#[test]
fn no_refusal_changes_a_ref_of_the_remote_or_a_branch_or_tag_of_the_checkout() {
    let l = lines();
    let args = l.args("integration", "development");
    l.refused(2, "full 40", &with(args.clone(), "--head", "development"));
    l.advance("integration", &[("src/b.txt", "integration's\n")]);
    l.refused(7, "moved", &args);
    l.refused(6, "not checked", &l.args("integration", "development"));
    l.advance("development", &[("src/b.txt", "development's\n")]);
    l.refused(3, "conflicts", &l.args("integration", "development"));
    let main = l.at("main");
    git_in(
        &l.f.remote,
        &["update-ref", "refs/heads/development", &main],
    );
    l.refused(
        4,
        "nothing to promote",
        &l.args("integration", "development"),
    );
}

#[test]
fn help_names_promote_and_its_two_pairs() {
    let help = Fixture::new().ok(&["--help"]).out;
    for part in [
        "promote --into",
        "--expect-base",
        "development into integration",
        "integration into main",
    ] {
        assert!(help.contains(part), "{help}");
    }
}
