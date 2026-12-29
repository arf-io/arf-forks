//! The releases to attempt now, for a workflow to loop over.

use crate::config::Config;
use crate::error::{Error, Result};
use crate::model::{Fork, State};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Attempt {
    pub tag: String,
    pub line: String,
    /// The name the release would get.
    pub release: String,
    /// The release whose series would be replayed, as things stand now.
    pub previous: String,
}

#[derive(Debug)]
pub struct Plan {
    pub attempts: Vec<Attempt>,
    /// The new tags that no line can take.
    pub refused: Vec<String>,
}

/// For each line its newest new upstream tag; with `all` every new tag, oldest first.
pub fn plan(fork: &Fork, config: &Config, all: bool) -> Result<Plan> {
    let mut refused = Vec::new();
    let releases = fork.releases(config)?;
    let state = State::read(fork, config, &releases)?;
    state.require_releases(fork, &releases)?;
    let mut new: [Vec<(String, String)>; 2] = Default::default();
    for (tag, commit) in fork.upstream_tags(config)? {
        match state.line_of_new(fork, config, &releases, &tag, &commit) {
            Ok(Some(line)) => new[usize::from(line == config.lines.next)].push((tag, commit)),
            Ok(None) => {}
            Err(e @ Error::NotContinuation(_)) => refused.push(e.to_string()),
            Err(e) => return Err(e),
        }
    }
    let mut out = Vec::new();
    for (tags, (line, source)) in new.iter().zip([
        (&state.main, state.main.release.as_ref()),
        (&state.next, state.next_source()),
    ]) {
        let skip = if all { 0 } else { tags.len().saturating_sub(1) };
        let Some(source) = source else { continue };
        if tags.len() == skip {
            continue;
        }
        let of_line = state.config_of(fork, &line.name)?;
        for (tag, _) in &tags[skip..] {
            out.push(Attempt {
                tag: tag.clone(),
                line: line.name.clone(),
                release: format!("{tag}-arf-{}", fork.next_build(&of_line, &releases, tag)),
                previous: source.name.clone(),
            });
        }
    }
    Ok(Plan {
        attempts: out,
        refused,
    })
}
