//! Publish a candidate: one atomic push of the line, the release tag and, when the remote
//! lacks it, the upstream tag.

use crate::config::parse_release;

use crate::error::{Error, Result};
use crate::model::{Fork, RELEASE_REFS, UPSTREAM_REFS};
use crate::release::message_line;
use crate::verify::{candidate_commit, verify, Target};

#[derive(Debug)]
pub struct Published {
    pub release: String,
    pub line: String,
    pub commit: String,
    pub pushed: bool,
    /// The upstream tag, when the remote lacked it and it goes in the same push.
    pub upstream_tag: Option<String>,
    /// Things left as they were, for the person to know.
    pub notes: Vec<String>,
}

pub fn publish(
    fork: &Fork,
    name: &str,
    expect: Option<&str>,
    dry_run: bool,
    config_from: Option<&str>,
) -> Result<Published> {
    let git = &fork.git;
    let commit = candidate_commit(fork, name)?;
    if let Some(expect) = expect {
        let wanted = git
            .commit_id(expect)?
            .ok_or_else(|| Error::Remote(format!("expected commit {expect} is not here")))?;
        if wanted != commit {
            return Err(Error::Remote(format!(
                "candidate {name} is {commit}, not the expected {wanted}"
            )));
        }
    }
    // The ref is not read again: what is verified is what is pushed.
    let composed = Target::Composed {
        name: name.to_string(),
        commit: commit.clone(),
    };
    verify(fork, &composed, config_from)?;

    let object = git.commit(&commit)?;
    let head = object
        .parents
        .first()
        .cloned()
        .ok_or_else(|| Error::Verify(vec![format!("parents: {name}: has none")]))?;
    let line = message_line(&object.message)
        .ok_or_else(|| Error::Verify(vec![format!("{name}: no Line: in the message")]))?;
    let branch_ref = format!("refs/heads/{line}");
    let tag_ref = format!("refs/tags/{name}");

    if let Some(local) = git.commit_id(&tag_ref)? {
        if local != commit {
            return Err(Error::Remote(format!(
                "tag {name} exists here and is {local}"
            )));
        }
    }
    let (upstream, _) = parse_release(name)
        .ok_or_else(|| Error::Usage(format!("{name} is not of the form <tag>-arf-<N>")))?;
    // Ours is upstream's own; the remote gets it as an ordinary tag.
    let source_ref = format!("{UPSTREAM_REFS}{upstream}");
    let upstream_ref = format!("refs/tags/{upstream}");
    // An annotated tag is listed a second time, peeled to its commit.
    let peeled_ref = format!("{upstream_ref}^{{}}");
    let remote = remote_refs(fork, &[&branch_ref, &tag_ref, &upstream_ref, &peeled_ref])?;
    let listed = |wanted: &str| remote.iter().find(|(r, _)| r == wanted).map(|(_, id)| id);
    let missing = || {
        Error::Usage(format!(
            "no upstream tag {upstream} here; run fetch-upstream"
        ))
    };
    // The tag's own object, looked up once, and the commit it leads to.
    let spec = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &source_ref,
    ];
    let source = git.text(&spec).map_err(|_| missing())?;
    let ours = git.commit_id(&source)?.ok_or_else(missing)?;
    let theirs = listed(&peeled_ref).or_else(|| listed(&upstream_ref));
    if let Some(theirs) = theirs {
        if *theirs != ours {
            return Err(Error::Remote(format!(
                "tag {upstream} on {} points at {theirs}, not at {ours}",
                fork.remote
            )));
        }
    }
    let upstream_tag = theirs.is_none().then(|| upstream.to_string());
    if remote.iter().any(|(r, _)| *r == tag_ref) {
        let releases = fork.releases(&fork.bootstrap(config_from)?)?;
        return Err(Error::Remote(match releases.stray_named(name) {
            Some(stray) => format!(
                "a stray tag {name} is in the way on {}: {}",
                fork.remote, stray.reason
            ),
            None => format!("tag {name} exists on {}", fork.remote),
        }));
    }
    let line_there = remote.iter().find(|(r, _)| *r == branch_ref);
    // What the push expects to find on the line: nothing, for one that is to be made.
    let expected = if line_there.is_some() { &head } else { "" };
    match line_there {
        Some((_, at)) if *at == head => {}
        Some((_, at)) => {
            return Err(Error::Remote(format!(
                "line {line} moved on {}: it is {at}, the release was made on {head}",
                fork.remote
            )))
        }
        None => {
            // A line that is not there yet: the release must not follow one of its own.
            let before = git.commit(&head)?;
            let follows = before.parents.len() == 2
                && message_line(&before.message).as_deref() == Some(&line);
            if follows {
                return Err(Error::Remote(format!(
                    "line {line} is gone from {}",
                    fork.remote
                )));
            }
        }
    }

    let mut published = Published {
        release: name.to_string(),
        line: line.clone(),
        commit: commit.clone(),
        pushed: false,
        upstream_tag,
        notes: Vec::new(),
    };
    if dry_run {
        return Ok(published);
    }

    // A lease lets the remote update a ref that is not an ancestor, so this is made sure of
    // here: the line only ever moves forward.
    if !git.is_ancestor(&head, &commit)? {
        return Err(Error::Other(format!(
            "{commit} does not descend from {head}; nothing is pushed"
        )));
    }
    // Every ref written has to be as it was looked at, or nothing is.
    let lease = |name: &str, expected: &str| format!("--force-with-lease={name}:{expected}");
    let mut args = vec![
        "push".to_string(),
        "--atomic".into(),
        "--no-follow-tags".into(),
        "--no-signed".into(),
        lease(&branch_ref, expected),
        lease(&tag_ref, ""),
    ];
    if published.upstream_tag.is_some() {
        args.push(lease(&upstream_ref, ""));
    }
    args.extend([
        "--end-of-options".into(),
        fork.remote.clone(),
        format!("{commit}:{branch_ref}"),
        format!("{commit}:{tag_ref}"),
    ]);
    if published.upstream_tag.is_some() {
        args.push(format!("{source}:{upstream_ref}"));
    }
    let pushed = git.reach(&args, None).map_err(|e| match e {
        Error::Remote(why) => Error::Remote(format!(
            "{why}; whether the push arrived is not known: look at {}",
            fork.remote
        )),
        other => other,
    })?;
    if !pushed.status.success() {
        // A hook here may say why on either stream.
        let said = [pushed.stdout, pushed.stderr].concat();
        return Err(Error::Remote(format!(
            "the push was refused: {}",
            String::from_utf8_lossy(&said).trim()
        )));
    }
    published.pushed = true;

    // The push is done: what fails from here on is reported, not turned into a failed publish.
    if let Err(e) = git.bytes(&["update-ref", &format!("{RELEASE_REFS}{name}"), &commit]) {
        published
            .notes
            .push(format!("release {name} not recorded here: {e}"));
    }
    if let Err(e) = git.bytes(&["update-ref", &tag_ref, &commit]) {
        published
            .notes
            .push(format!("local tag {name} not made: {e}"));
    }
    if let Err(e) = move_local_branch(fork, &branch_ref, &commit) {
        published.notes.push(format!("local {line} not moved: {e}"));
    }
    Ok(published)
}

/// The refs of the remote among `wanted`, asked at the address a push goes to.
pub fn remote_refs(fork: &Fork, wanted: &[&str]) -> Result<Vec<(String, String)>> {
    let url = fork
        .git
        .text(&["remote", "get-url", "--push", "--", &fork.remote])
        .map_err(|_| Error::Usage(format!("no remote {}", fork.remote)))?;
    let mut args = vec!["ls-remote", "--end-of-options", url.as_str()];
    args.extend_from_slice(wanted);
    let unread = |why: String| Error::Remote(format!("cannot read {}: {why}", fork.remote));
    let out = fork
        .git
        .reach(&args, None)
        .map_err(|e| unread(e.to_string()))?;
    if !out.status.success() {
        return Err(unread(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, name)| (name.to_string(), id.to_string()))
        .collect())
}

/// Fast-forward the local branch of the line, if there is one and no work tree has it.
fn move_local_branch(fork: &Fork, branch_ref: &str, commit: &str) -> Result<()> {
    let git = &fork.git;
    let Some(at) = git.commit_id(branch_ref)? else {
        return Ok(());
    };
    let checked_out = format!("branch {branch_ref}");
    if git
        .lines(&["worktree", "list", "--porcelain"])?
        .contains(&checked_out)
    {
        return Err(Error::Other("it is checked out".into()));
    }
    if !git.is_ancestor(&at, commit)? {
        return Err(Error::Other("it has commits of its own".into()));
    }
    git.bytes(&["update-ref", branch_ref, commit, &at])?;
    Ok(())
}
