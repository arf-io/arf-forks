//! Fetch upstream's tags into `refs/arf/upstream/`. A tag that is here already is moved only
//! when the caller names it.

use crate::config::{is_release_form, local_upstream_allowed, Config};
use crate::error::{Error, Result};
use crate::git::utf8_lines;
use crate::model::{Fork, UPSTREAM_REFS};
use std::collections::HashMap;

#[derive(Debug)]
pub struct Fetched {
    pub new: Vec<String>,
    /// Upstream tags named like a release of a fork; they are never taken.
    pub skipped: Vec<String>,
    /// One sentence for each tag that upstream moved and that was left as it was.
    pub moved: Vec<String>,
}

/// `pin` is the address the caller expects the settings to name.
pub fn fetch_upstream(
    fork: &Fork,
    config: &Config,
    accept: &[String],
    pin: Option<&str>,
) -> Result<Fetched> {
    if let Some(pin) = pin.filter(|pin| *pin != config.url) {
        return Err(Error::UrlDiffers(format!(
            "upstream-url-differs: the settings say {:?}, the caller expects {pin:?}",
            config.url
        )));
    }
    let git = &fork.git;
    let there = list(
        fork,
        &[
            "ls-remote",
            "--tags",
            "--refs",
            "--end-of-options",
            &config.url,
        ],
    )?;
    let here: HashMap<String, String> = git
        .lines(&[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            UPSTREAM_REFS,
        ])?
        .iter()
        .filter_map(|l| l.split_once(' '))
        .filter_map(|(id, name)| Some((name.strip_prefix(UPSTREAM_REFS)?.to_string(), id.into())))
        .collect();
    let mut wanted = String::new();
    let mut fetched = Fetched {
        new: Vec::new(),
        skipped: Vec::new(),
        moved: Vec::new(),
    };
    let mut differing = Vec::new();
    for line in &there {
        let Some((id, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/tags/") else {
            continue;
        };
        if is_release_form(name) {
            fetched.skipped.push(name.to_string());
        } else if config.is_upstream_tag(name) {
            match here.get(name) {
                None => {
                    wanted.push_str(&format!("refs/tags/{name}:{UPSTREAM_REFS}{name}\n"));
                    fetched.new.push(name.to_string());
                }
                Some(mine) if mine != id => differing.push((name.to_string(), id.to_string())),
                Some(_) => {}
            }
        }
    }
    let releases = fork.releases(config)?;
    for (name, old, new) in moved(fork, config, &differing)? {
        if accept.contains(&name) {
            wanted.push_str(&format!("+refs/tags/{name}:{UPSTREAM_REFS}{name}\n"));
            continue;
        }
        let of_it: Vec<&str> = releases
            .by_name
            .values()
            .filter(|r| r.tag == name)
            .map(|r| r.name.as_str())
            .collect();
        let released = if of_it.is_empty() {
            format!("no release of {name} exists")
        } else {
            format!("a release of {name} exists: {}", of_it.join(", "))
        };
        fetched.moved.push(format!(
            "upstream-tag-moved: tag {name} moved from {old} to {new} and was not updated; \
             {released}; --accept-moved {name} takes the new one, and a release whose series \
             does not contain it is then a stray"
        ));
    }
    if !wanted.is_empty() {
        let out = git.transfer(
            local_upstream_allowed(),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-prune",
                "--no-prune-tags",
                "--no-write-fetch-head",
                "--no-recurse-submodules",
                "--stdin",
                "--end-of-options",
                &config.url,
            ],
            Some(wanted.as_bytes()),
        )?;
        if !out.status.success() {
            return Err(Error::Other(format!(
                "git fetch from {} failed: {}",
                config.url,
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }
    Ok(fetched)
}

/// What upstream answers to `ls-remote`, line by line.
fn list(fork: &Fork, args: &[&str]) -> Result<Vec<String>> {
    let out = fork.git.transfer(local_upstream_allowed(), args, None)?;
    if !out.status.success() {
        return Err(Error::Other(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(utf8_lines(&out.stdout))
}

/// Of the tags whose object differs, those that lead elsewhere now, with the old and the new
/// commit. A tag object made anew on the same commit has not moved.
fn moved(
    fork: &Fork,
    config: &Config,
    differing: &[(String, String)],
) -> Result<Vec<(String, String, String)>> {
    if differing.is_empty() {
        return Ok(Vec::new());
    }
    // Upstream lists an annotated tag a second time, peeled to its commit.
    let refs: Vec<String> = differing
        .iter()
        .flat_map(|(name, _)| {
            [
                format!("refs/tags/{name}"),
                format!("refs/tags/{name}^{{}}"),
            ]
        })
        .collect();
    let mut args = vec!["ls-remote", "--tags", "--end-of-options", &config.url];
    args.extend(refs.iter().map(String::as_str));
    let peeled: HashMap<String, String> = list(fork, &args)?
        .iter()
        .filter_map(|l| l.split_once('\t'))
        .map(|(id, name)| (name.to_string(), id.to_string()))
        .collect();
    let mut out = Vec::new();
    for (name, id) in differing {
        let new = peeled.get(&format!("refs/tags/{name}^{{}}")).unwrap_or(id);
        let old = fork.git.text(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{UPSTREAM_REFS}{name}^{{}}"),
        ])?;
        if *new != old {
            out.push((name.clone(), old, new.clone()));
        }
    }
    Ok(out)
}
