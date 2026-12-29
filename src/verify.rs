//! The invariants of a release. Each violation starts with the id of the invariant.

use crate::compose::{
    agents_name, agents_text, collisions, entry_line, insert_entry, owned_files, Tree,
};
use crate::config::{self, parse_release, Config, README};
use crate::error::{Error, Result};
use crate::model::{Fork, Release, Releases, Shipped};
use crate::release::line_gone_of;
use crate::release::{agents_base, message_line, still_current, upstream_commit, CANDIDATES};
use crate::replay::foreign_committer;

/// What is to be verified.
#[derive(Debug, Clone)]
pub enum Target {
    Release(String),
    Candidate(String),
    /// A candidate by the id it was looked up as, for a caller that goes on with that commit.
    Composed {
        name: String,
        commit: String,
    },
    All,
}

/// Verify and return the names of the releases checked.
pub fn verify(fork: &Fork, target: &Target, config_from: Option<&str>) -> Result<Vec<String>> {
    let first = match fork.bootstrap(config_from) {
        Ok(first) => first,
        Err(e) => {
            // With `main` gone from the remote there are no settings there either. A candidate
            // for it is late, and that is what to say.
            let commit = match target {
                Target::Candidate(name) => Some(candidate_commit(fork, name)?),
                Target::Composed { commit, .. } => Some(commit.clone()),
                _ => None,
            };
            if let Some(commit) = commit {
                line_gone_of(fork, &commit)?;
            }
            return Err(e);
        }
    };
    let releases = fork.releases(&first)?;
    let mut heads = Vec::new();
    for line in [&first.lines.main, &first.lines.next] {
        if let Some(head) = fork.line_head(&first, line)? {
            heads.push((line.clone(), head.commit));
        }
    }
    let mut violations = Vec::new();
    let mut checked = Vec::new();
    match target {
        Target::Release(name) => match releases.stray_named(name) {
            Some(stray) => violations.push(format!("stray: {name}: {}", stray.reason)),
            None => {
                let release = releases.get(name)?;
                violations.extend(check_release(fork, &releases, name, &release.commit)?);
                checked.push(name.clone());
            }
        },
        Target::Candidate(name) => {
            let commit = candidate_commit(fork, name)?;
            let composed = Target::Composed {
                name: name.clone(),
                commit,
            };
            return verify(fork, &composed, config_from);
        }
        Target::Composed { name, commit } => {
            // Before it is judged: one that is late is not wrong.
            still_current(fork, commit, config_from)?;
            violations.extend(check_release(fork, &releases, name, commit)?);
            checked.push(name.clone());
        }
        Target::All => {
            for (line, head) in &heads {
                for commit in chain(fork, head)? {
                    let Some(release) = releases.newest_at(&commit) else {
                        continue;
                    };
                    if !checked.contains(&release.name) {
                        violations.extend(check_release(fork, &releases, &release.name, &commit)?);
                        checked.push(release.name.clone());
                    }
                }
                violations.extend(check_head(fork, &releases, line, head)?);
            }
            for stray in &releases.strays {
                violations.push(format!("stray: {}: {}", stray.name, stray.reason));
            }
        }
    }
    if violations.is_empty() {
        Ok(checked)
    } else {
        Err(Error::Verify(violations))
    }
}

pub fn candidate_commit(fork: &Fork, name: &str) -> Result<String> {
    fork.git
        .commit_id(&format!("{CANDIDATES}{name}"))?
        .ok_or_else(|| Error::Usage(format!("no candidate {name}")))
}

fn chain(fork: &Fork, head: &str) -> Result<Vec<String>> {
    fork.git.lines(&["rev-list", "--first-parent", head])
}

/// The invariants of the release commit `m` under the name `name`.
pub fn check_release(fork: &Fork, releases: &Releases, name: &str, m: &str) -> Result<Vec<String>> {
    let mut found = Vec::new();
    let mut fail = |id: &str, detail: String| found.push(format!("{id}: {name}: {detail}"));
    let Some((tag, _)) = parse_release(name) else {
        fail("name", "not of the form <tag>-arf-<N>".into());
        return Ok(found);
    };
    let commit = fork.git.commit(m)?;
    let [p1, p2] = commit.parents.as_slice() else {
        fail(
            "parents",
            format!("has {} parents, not two", commit.parents.len()),
        );
        return Ok(found);
    };
    // The configuration of the head it was composed from: M cannot redefine its own rules.
    let config = match fork.config_at(p1) {
        Ok(config) => config,
        Err(e) => {
            fail("first-parent", format!("{p1} is no head of the fork: {e}"));
            return Ok(found);
        }
    };
    let tag_commit = match upstream_commit(fork, &config, tag) {
        Ok(id) => id,
        Err(e) => {
            fail("tag", format!("release of an unknown upstream tag: {e}"));
            return Ok(found);
        }
    };

    let upstream = fork.git.tree(&tag_commit)?;
    let head = fork.git.tree(p1)?;
    let series = fork.git.tree(p2)?;
    let tree = fork.git.tree(m)?;

    let collided = collisions(&config, &upstream, &head);
    if !collided.is_empty() {
        fail(
            "collision",
            format!("upstream has owned paths: {}", collided.join(", ")),
        );
    }
    let agents = match agents_name(&upstream) {
        Ok(agents) => agents,
        Err(e) => {
            fail("collision", e.to_string());
            return Ok(found);
        }
    };

    let identity = &config.identity;
    if !identity.is(&commit.author_name, &commit.author_email)
        || !identity.is(&commit.committer_name, &commit.committer_email)
    {
        fail(
            "identity",
            "the release commit's author and committer are not the fork's identity".into(),
        );
    }

    let commits = match fork.series(&tag_commit, p2) {
        Ok(commits) => Some(commits),
        Err(Error::NotLinear(why)) => {
            fail("series-linear", why);
            None
        }
        Err(e) => return Err(e),
    };
    if let Some(commits) = &commits {
        if let Some((c, committer)) = foreign_committer(&fork.git, identity, commits)? {
            fail(
                "series-committer",
                format!("series commit {c} has the committer {committer}"),
            );
        }
        if let Some((c, paths)) = fork.owned_in_series(&config, &tag_commit, commits)? {
            fail(
                "series-owned",
                format!("series commit {c} changes {}", paths.join(", ")),
            );
        }
    }

    // Outside the fork's own files the release is the series.
    let outside = |t: &Tree| -> Tree {
        t.iter()
            .filter(|(p, _)| !config.owned.matches(p) && p.as_slice() != agents.as_bytes())
            .map(|(p, e)| (p.clone(), e.clone()))
            .collect()
    };
    let differing = differences(&outside(&tree), &outside(&series));
    if !differing.is_empty() {
        fail("tree", format!("differs from the series in {differing}"));
    }

    let mut ours = owned_files(&config, &tree);
    let mut before = owned_files(&config, &head);
    let new_readme = ours.remove(README.as_bytes());
    let old_readme = before.remove(README.as_bytes());
    let differing = differences(&ours, &before);
    if !differing.is_empty() {
        fail("owned", format!("owned files changed: {differing}"));
    }
    if new_readme.map(|e| e.mode) != old_readme.map(|e| e.mode) {
        fail("owned", format!("{README} changed its mode or is gone"));
    }

    if let Some(commits) = &commits {
        let old = fork.git.file(p1, README)?.unwrap_or_default();
        let new = fork.git.file(m, README)?.unwrap_or_default();
        if !one_entry(&old, &new, name, commit.committer_time, tag, commits.len()) {
            fail(
                "changelog",
                format!("{README} does not differ by exactly the entry of this release"),
            );
        }
    }

    // The releases below P1, and what was committed on top of the newest one.
    let (between, shipped) = fork.shipped_on(p1, releases)?;
    let base_commit = match agents_base(fork, &config, &shipped) {
        Ok(id) => id,
        Err(e) => {
            fail("tag", e.to_string());
            return Ok(found);
        }
    };
    let text = agents_text(fork, &config, &head, base_commit.as_deref())?;
    if tree.get(agents.as_bytes()) != text.as_ref() {
        fail("agents", format!("{agents} is not the fork's agents file"));
    }

    if let Shipped::Release(base) = &shipped {
        for (id, path) in foreign_changes(fork, &config, base, &between)? {
            fail(
                "first-parent",
                format!("commit {id} after {} changes {path}", base.name),
            );
        }
    }
    let line = message_line(&commit.message).unwrap_or_default();
    if line != config.lines.main && line != config.lines.next {
        fail(
            "first-parent",
            format!("no line {line:?} in the configuration"),
        );
    } else {
        let head = match fork.line_head(&config, &line)? {
            Some(head) => Some(head),
            None => fork.head(&config.lines.main)?,
        };
        if let Some(head) = head {
            if !chain(fork, &head.commit)?.iter().any(|c| c == p1) {
                fail(
                    "first-parent",
                    format!("{p1} was never the head of line {line}"),
                );
            }
        }
    }
    Ok(found)
}

/// Whether `new` is `old` with the one change log entry of this release inserted.
fn one_entry(old: &[u8], new: &[u8], name: &str, date: i64, tag: &str, patches: usize) -> bool {
    let plain = entry_line(name, date, tag, patches, None);
    // Releases made before the count was spelled "1 patch" keep their entry for good.
    let former = (patches == 1).then(|| format!("{plain}es"));
    new.split(|&b| b == b'\n').any(|line| {
        let Ok(line) = std::str::from_utf8(line) else {
            return false;
        };
        let ours = [Some(&plain), former.as_ref()]
            .into_iter()
            .flatten()
            .any(|entry| {
                line.strip_prefix(entry.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(", "))
            });
        ours && insert_entry(old, line).is_some_and(|expected| expected == new)
    })
}

fn differences(a: &Tree, b: &Tree) -> String {
    let mut paths: Vec<_> = a
        .keys()
        .chain(b.keys())
        .filter(|p| a.get(*p) != b.get(*p))
        .collect();
    paths.sort();
    paths.dedup();
    paths
        .iter()
        .take(10)
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Commits on a line after `base` that change something that is not the fork's own.
fn foreign_changes(
    fork: &Fork,
    config: &Config,
    base: &Release,
    commits: &[String],
) -> Result<Vec<(String, String)>> {
    let upstream = fork.git.tree(&upstream_commit(fork, config, &base.tag)?)?;
    let agents = agents_name(&upstream)?;
    let mut out = Vec::new();
    for id in commits {
        let first_parent = format!("{id}^1");
        let foreign = fork
            .git
            .changed_paths(&first_parent, id)?
            .into_iter()
            .find(|p| !config.owned.matches(p) && p.as_slice() != agents.as_bytes());
        if let Some(path) = foreign {
            out.push((id.clone(), String::from_utf8_lossy(&path).into_owned()));
        }
    }
    Ok(out)
}

/// A line's head is a release, or has only changes of the fork's own files above the newest.
fn check_head(fork: &Fork, releases: &Releases, line: &str, head: &str) -> Result<Vec<String>> {
    let (above, shipped) = fork.shipped_on(head, releases)?;
    let release = match shipped {
        Shipped::Release(release) if !above.is_empty() => release,
        Shipped::Lost(commit) => {
            return Ok(vec![format!(
                "head: {line}: no release names the release commit {commit}"
            )])
        }
        Shipped::Release(_) | Shipped::Nothing => return Ok(Vec::new()),
    };
    if fork.git.file(head, config::PATH)?.is_none() {
        return Ok(vec![format!("head: {line} has no {}", config::PATH)]);
    }
    let config = fork.config_at(head)?;
    Ok(foreign_changes(fork, &config, &release, &above)?
        .into_iter()
        .map(|(id, path)| {
            format!(
                "head: {line}: commit {id} after {} changes {path}",
                release.name
            )
        })
        .collect())
}
