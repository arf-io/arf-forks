//! Compose a release commit: the series' tree, the fork's own files, the agents file and one
//! change log entry.

use crate::config::{Config, AGENTS, AGENTS_OVERRIDE, README};
use crate::error::{Error, Result};
use crate::git::{Entry, NewCommit};
use crate::model::{Fork, UPSTREAM_REFS};
use std::collections::{BTreeMap, BTreeSet};

pub const MARKER: &str = "<!-- arf:changelog -->";

pub type Tree = BTreeMap<Vec<u8>, Entry>;

/// The name the fork's agents file has on top of an upstream tag.
pub fn agents_name(upstream: &Tree) -> Result<&'static str> {
    let has = |name: &str| upstream.contains_key(name.as_bytes());
    match (has(AGENTS), has(AGENTS_OVERRIDE)) {
        (true, true) => Err(Error::Collision(vec![AGENTS_OVERRIDE.to_string()])),
        (true, false) => Ok(AGENTS_OVERRIDE),
        (false, _) => Ok(AGENTS),
    }
}

/// The fork's agents text in `head`. `base` is the upstream commit of the newest release on the
/// first-parent chain of `head`, or `None` before the first release.
pub fn agents_text(
    fork: &Fork,
    config: &Config,
    head: &Tree,
    base: Option<&str>,
) -> Result<Option<Entry>> {
    let base = base.map(|c| fork.git.tree(c)).transpose()?;
    let upstreams = |name: &str| {
        base.as_ref()
            .is_some_and(|t| t.contains_key(name.as_bytes()))
    };
    if let Some(entry) = head.get(AGENTS_OVERRIDE.as_bytes()) {
        if !upstreams(AGENTS_OVERRIDE) {
            return Ok(Some(entry.clone()));
        }
    }
    let Some(entry) = head.get(AGENTS.as_bytes()) else {
        return Ok(None);
    };
    let ours = match base {
        Some(_) => !upstreams(AGENTS),
        // No release says where the file came from: it is ours unless an upstream tag has
        // the very same one.
        None => {
            let specs: Vec<String> = fork
                .upstream_tags(config)?
                .iter()
                .map(|(name, _)| format!("{UPSTREAM_REFS}{name}:{AGENTS}"))
                .collect();
            specs.is_empty()
                || !fork
                    .batch_ids(&specs)?
                    .iter()
                    .any(|id| id.as_deref() == Some(entry.id.as_str()))
        }
    };
    Ok(ours.then(|| entry.clone()))
}

/// Paths of the upstream tag that stand where the fork's own files are or will be.
pub fn collisions(config: &Config, upstream: &Tree, head: &Tree) -> Vec<String> {
    let mut found: BTreeSet<&Vec<u8>> = upstream
        .keys()
        .filter(|p| config.owned.matches(p))
        .collect();
    for own in head.keys().filter(|p| config.owned.matches(p)) {
        // A file of upstream where we need a folder, or a folder where we need a file.
        for (at, _) in own.iter().enumerate().filter(|(_, &b)| b == b'/') {
            if let Some((path, _)) = upstream.get_key_value(&own[..at]) {
                found.insert(path);
            }
        }
        let mut folder = own.clone();
        folder.push(b'/');
        if let Some((path, _)) = upstream.range(folder.clone()..).next() {
            if path.starts_with(&folder) {
                found.insert(path);
            }
        }
    }
    found
        .into_iter()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect()
}

/// The fork's own files of a tree.
pub fn owned_files(config: &Config, tree: &Tree) -> Tree {
    tree.iter()
        .filter(|(p, _)| config.owned.matches(p))
        .map(|(p, e)| (p.clone(), e.clone()))
        .collect()
}

/// Insert `entry` directly after the marker line; `None` when there is no marker line.
pub fn insert_entry(readme: &[u8], entry: &str) -> Option<Vec<u8>> {
    let mut end = 0;
    for line in readme.split_inclusive(|&b| b == b'\n') {
        end += line.len();
        if line.trim_ascii() == MARKER.as_bytes() {
            let mut out = readme[..end].to_vec();
            if !line.ends_with(b"\n") {
                out.push(b'\n');
            }
            out.extend_from_slice(entry.as_bytes());
            out.push(b'\n');
            out.extend_from_slice(&readme[end..]);
            return Some(out);
        }
    }
    None
}

/// The day of a unix time, in UTC, as `YYYY-MM-DD`.
pub fn day(seconds: i64) -> String {
    // Days from the civil calendar's own arithmetic: years start in March.
    let z = seconds.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `1 patch`, `2 patches`.
fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn entry_line(
    release: &str,
    date: i64,
    tag: &str,
    patches: usize,
    note: Option<&str>,
) -> String {
    let mut line = format!(
        "- **{release}** ({}): upstream {tag}; {}",
        day(date),
        counted(patches, "patch", "patches")
    );
    if let Some(note) = note {
        line.push_str(", ");
        line.push_str(note);
    }
    line
}

pub struct Composition<'a> {
    pub tag: &'a str,
    pub tag_commit: &'a str,
    pub series_head: &'a str,
    pub patches: usize,
    /// First parent: the head of the line before this release.
    pub head: &'a str,
    /// The upstream commit of the newest release on the first-parent chain of `head`.
    pub head_base: Option<&'a str>,
    pub line: &'a str,
    pub build: u64,
    pub date: i64,
    pub note: Option<&'a str>,
    pub previous: Option<&'a str>,
}

/// Write the release commit and return its id and tree. No ref is touched.
pub fn compose(fork: &Fork, config: &Config, c: &Composition<'_>) -> Result<(String, String)> {
    let upstream = fork.git.tree(c.tag_commit)?;
    let head = fork.git.tree(c.head)?;
    let collided = collisions(config, &upstream, &head);
    if !collided.is_empty() {
        return Err(Error::Collision(collided));
    }
    let agents = agents_name(&upstream)?;
    let text = agents_text(fork, config, &head, c.head_base)?;

    let release = format!("{}-arf-{}", c.tag, c.build);
    let readme = fork
        .git
        .file(c.head, README)?
        .ok_or_else(|| Error::Config(format!("{} has no {README}", c.head)))?;
    let entry = entry_line(&release, c.date, c.tag, c.patches, c.note);
    let readme = insert_entry(&readme, &entry)
        .ok_or_else(|| Error::Config(format!("{README} has no line {MARKER}")))?;

    let series = fork.git.tree(c.series_head)?;
    let mut own = owned_files(config, &head);
    if let Some(file) = own.get_mut(README.as_bytes()) {
        file.id = fork.git.write_blob(&readme)?;
    }
    let mut changes: Vec<(Vec<u8>, Option<Entry>)> = owned_files(config, &series)
        .into_keys()
        .filter(|p| !own.contains_key(p))
        .map(|p| (p, None))
        .collect();
    changes.extend(own.into_iter().map(|(p, e)| (p, Some(e))));
    if text.is_some() || series.contains_key(agents.as_bytes()) {
        changes.push((agents.as_bytes().to_vec(), text));
    }
    let tree = fork.git.compose_tree(c.series_head, &changes)?;

    let message = format!(
        "Release {release}\n\nUpstream: {} ({})\nSeries: {} ({})\nLine: {}\nPrevious: {}\n",
        c.tag,
        c.tag_commit,
        counted(c.patches, "commit", "commits"),
        c.series_head,
        c.line,
        c.previous.unwrap_or("none"),
    );
    let date = format!("@{} +0000", c.date);
    let identity = &config.identity;
    let commit = fork.git.commit_tree(&NewCommit {
        tree: &tree,
        parents: &[c.head, c.series_head],
        author_name: identity.name.as_bytes(),
        author_email: identity.email.as_bytes(),
        author_date: &date,
        committer_name: &identity.name,
        committer_email: &identity.email,
        committer_date: &date,
        encoding: None,
        message: message.as_bytes(),
    })?;
    Ok((commit, tree))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(86_399), "1970-01-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_700_000_000), "2023-11-14");
        assert_eq!(day(1_798_761_599), "2026-12-31");
    }

    #[test]
    fn the_entry_goes_right_after_the_marker() {
        let readme = format!("# x\n\n{MARKER}\n- old\n");
        let out = insert_entry(readme.as_bytes(), "- new").unwrap();
        assert_eq!(out, format!("# x\n\n{MARKER}\n- new\n- old\n").into_bytes());
        let out = insert_entry(MARKER.as_bytes(), "- new").unwrap();
        assert_eq!(out, format!("{MARKER}\n- new\n").into_bytes());
    }

    #[test]
    fn without_a_marker_line_nothing_is_inserted() {
        assert_eq!(insert_entry(b"# x\n", "- new"), None);
        let quoted = format!("the `{MARKER}` line\n");
        assert_eq!(insert_entry(quoted.as_bytes(), "- new"), None);
    }

    #[test]
    fn collisions_cover_files_and_folders() {
        let config = Config::parse(
            br#"
[fork]
name = "x"
[upstream]
url = "https://example.org/u.git"
tags = 'x'
series = '(x)'
[lines]
main = "main"
next = "next"
[identity]
name = "n"
email = "e"
[owned]
paths = ["ARF-README.md", "arf/", "doc/ours"]
"#,
        )
        .unwrap();
        let tree = |paths: &[&str]| -> Tree {
            paths
                .iter()
                .map(|p| {
                    let entry = Entry {
                        mode: "100644".into(),
                        id: "0".into(),
                    };
                    (p.as_bytes().to_vec(), entry)
                })
                .collect()
        };
        let head = tree(&["ARF-README.md", "arf/fork.toml", "doc/ours"]);
        assert!(collisions(&config, &tree(&["a", "doc/theirs"]), &head).is_empty());
        for (theirs, hit) in [
            ("arf/x", "arf/x"),
            ("arf", "arf"),
            ("doc", "doc"),
            ("doc/ours/deeper", "doc/ours/deeper"),
        ] {
            assert_eq!(collisions(&config, &tree(&[theirs]), &head), [hit]);
        }
    }
}
