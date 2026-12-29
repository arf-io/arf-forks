//! Replay a series onto a new upstream tag, without a work tree.

use crate::config::Identity;
use crate::error::{Conflict, Error, Result};
use crate::git::{CommitObject, Git, NewCommit};
use serde::Serialize;

/// A commit of the series of a release.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SeriesCommit {
    /// The commit of the previous series it comes from.
    pub old: Option<String>,
    pub new: String,
    pub subject: String,
    /// Whether the patch-id differs from the previous one.
    pub changed: bool,
}

/// A patch that upstream already has.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Dropped {
    pub old: String,
    pub subject: String,
}

/// A commit that was re-created so that the fork is its committer.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Recommitted {
    pub old: String,
    pub new: String,
    pub subject: String,
}

/// The first commit of `series` whose committer is not `identity`, with that committer.
pub fn foreign_committer(
    git: &Git,
    identity: &Identity,
    series: &[String],
) -> Result<Option<(String, String)>> {
    for id in series {
        let commit = git.commit(id)?;
        if !identity.is(&commit.committer_name, &commit.committer_email) {
            let committer = format!(
                "{} <{}>",
                String::from_utf8_lossy(&commit.committer_name),
                String::from_utf8_lossy(&commit.committer_email)
            );
            return Ok(Some((id.clone(), committer)));
        }
    }
    Ok(None)
}

/// Re-create `series` (oldest first) on `onto` with the same trees, authors and messages; the
/// committer is `identity` at the author date, so the same inputs give the same ids.
pub fn recommit(
    git: &Git,
    identity: &Identity,
    series: &[String],
    onto: &str,
) -> Result<Vec<Recommitted>> {
    let mut head = onto.to_string();
    let mut out = Vec::new();
    for old in series {
        let commit = git.commit(old)?;
        head = copy(git, identity, &commit, &commit.tree, &head)?;
        out.push(Recommitted {
            old: old.clone(),
            new: head.clone(),
            subject: commit.subject(),
        });
    }
    Ok(out)
}

fn copy(
    git: &Git,
    identity: &Identity,
    commit: &CommitObject,
    tree: &str,
    parent: &str,
) -> Result<String> {
    let date = format!("@{}", commit.author_date);
    git.commit_tree(&NewCommit {
        tree,
        parents: &[parent],
        author_name: &commit.author_name,
        author_email: &commit.author_email,
        author_date: &date,
        committer_name: &identity.name,
        committer_email: &identity.email,
        committer_date: &date,
        encoding: commit.encoding.as_deref(),
        message: &commit.message,
    })
}

#[derive(Debug)]
pub struct Replayed {
    pub head: String,
    pub commits: Vec<SeriesCommit>,
    pub dropped: Vec<Dropped>,
}

/// Cherry-pick `series` (oldest first) onto `onto`. Author and message are kept, the
/// committer is `identity` at the author date, so the same inputs give the same ids.
pub fn replay(git: &Git, identity: &Identity, series: &[String], onto: &str) -> Result<Replayed> {
    // Neither the work tree nor anybody's settings have a say in how a commit is merged.
    let git = &git.private()?;
    let mut out = Replayed {
        head: onto.to_string(),
        commits: Vec::new(),
        dropped: Vec::new(),
    };
    for (index, old) in series.iter().enumerate() {
        let commit = git.commit(old)?;
        let parent = commit
            .parents
            .first()
            .ok_or_else(|| Error::NotLinear(format!("series commit {old} has no parent")))?;
        let merged = git.run(
            &[
                // The attributes are those of the tree the commit is replayed onto.
                &format!("--attr-source={}", out.head),
                "merge-tree",
                "--write-tree",
                "--no-messages",
                "--name-only",
                "-z",
                &format!("--merge-base={parent}"),
                &out.head,
                old,
            ],
            &[],
            None,
        )?;
        let mut records = merged
            .stdout
            .split(|&b| b == 0)
            .filter(|r| !r.is_empty())
            .map(|r| String::from_utf8_lossy(r).into_owned());
        match merged.status.code() {
            Some(0) => {}
            Some(1) => {
                records.next();
                return Err(Error::Conflict(Conflict {
                    position: index + 1,
                    total: series.len(),
                    commit: old.clone(),
                    subject: commit.subject(),
                    files: records.collect(),
                }));
            }
            _ => {
                return Err(Error::Other(format!(
                    "git merge-tree failed on {old}: {}",
                    String::from_utf8_lossy(&merged.stderr).trim()
                )))
            }
        }
        let tree = records
            .next()
            .ok_or_else(|| Error::Other("git merge-tree gave no tree".into()))?;
        // Empty now, though it was not empty before: upstream has it.
        if tree == git.tree_id(&out.head)? && commit.tree != git.tree_id(parent)? {
            out.dropped.push(Dropped {
                old: old.clone(),
                subject: commit.subject(),
            });
            continue;
        }
        let new = copy(git, identity, &commit, &tree, &out.head)?;
        out.commits.push(SeriesCommit {
            old: Some(old.clone()),
            changed: patch_id(git, old)? != patch_id(git, &new)?,
            subject: commit.subject(),
            new: new.clone(),
        });
        out.head = new;
    }
    Ok(out)
}

/// The patch-id of a commit; empty for a commit that changes nothing.
pub fn patch_id(git: &Git, commit: &str) -> Result<String> {
    let diff = git.bytes(&["diff-tree", "-p", "--full-index", "--no-commit-id", commit])?;
    let out = git.run(&["patch-id", "--stable"], &[], Some(&diff))?;
    if !out.status.success() {
        return Err(Error::Other(format!("git patch-id failed on {commit}")));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split(' ')
        .next()
        .unwrap_or_default()
        .to_string())
}

/// Describe a series that was handed in, against the previous one (empty for none).
pub fn compare_series(git: &Git, previous: &[String], new: &[String]) -> Result<Vec<SeriesCommit>> {
    let mut before = Vec::new();
    for old in previous {
        before.push((old, patch_id(git, old)?, git.commit(old)?.subject()));
    }
    let mut out = Vec::new();
    for commit in new {
        let id = patch_id(git, commit)?;
        let subject = git.commit(commit)?.subject();
        let same = before.iter().find(|(_, p, _)| *p == id);
        let changed = same.is_none();
        let old = same
            .or_else(|| before.iter().find(|(_, _, s)| *s == subject))
            .map(|(old, _, _)| (*old).clone());
        out.push(SeriesCommit {
            old,
            new: commit.clone(),
            subject,
            changed,
        });
    }
    Ok(out)
}
