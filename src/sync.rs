//! Bring what the fork's remote has: the heads of its branches, and its release tags into
//! `refs/arf/releases/`. Its other tags are not looked at.

use crate::config::parse_release;
use crate::error::{Error, Result};
use crate::git::utf8_lines;
use crate::model::{Fork, RELEASE_REFS};
use std::collections::BTreeSet;

/// Mirror the remote. A release or a branch that is gone there is gone here too.
pub fn sync(fork: &Fork) -> Result<()> {
    let git = &fork.git;
    let remote = &fork.remote;
    git.text(&["remote", "get-url", "--", remote])
        .map_err(|_| Error::Usage(format!("no remote {remote}; --no-sync works without")))?;
    let listed = git.reach(
        &["ls-remote", "--tags", "--refs", "--end-of-options", remote],
        None,
    )?;
    if !listed.status.success() {
        return Err(Error::Remote(format!(
            "cannot read {remote}: {}",
            String::from_utf8_lossy(&listed.stderr).trim()
        )));
    }
    let there: BTreeSet<String> = utf8_lines(&listed.stdout)
        .iter()
        .filter_map(|l| l.split_once("\trefs/tags/"))
        .map(|(_, name)| name.to_string())
        .filter(|name| parse_release(name).is_some())
        .collect();

    let mut wanted = format!("+refs/heads/*:refs/remotes/{remote}/*\n");
    for name in &there {
        wanted.push_str(&format!("+refs/tags/{name}:{RELEASE_REFS}{name}\n"));
    }
    let out = git.reach(
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--prune",
            "--no-prune-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--stdin",
            "--end-of-options",
            remote,
        ],
        Some(wanted.as_bytes()),
    )?;
    if !out.status.success() {
        return Err(Error::Remote(format!(
            "git fetch from {remote} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    // git prunes under a pattern only; the release tags were asked for one by one.
    for here in git.lines(&["for-each-ref", "--format=%(refname)", RELEASE_REFS])? {
        let gone = here
            .strip_prefix(RELEASE_REFS)
            .is_some_and(|name| !there.contains(name));
        if gone {
            git.bytes(&["update-ref", "-d", &here])?;
        }
    }
    Ok(())
}
