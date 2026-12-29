//! Where the lines stand and what upstream has that they do not.

use crate::config::Config;
use crate::error::{Error, Result};
use crate::model::{Fork, LineState, State, Stray};
use crate::report::short;
use serde::Serialize;
use std::fmt::Write;

#[derive(Debug, Serialize)]
pub struct Status {
    pub fork: String,
    pub lines: Vec<Line>,
    /// The upstream tags known here, oldest first.
    pub tags: Vec<Tag>,
    /// Tags that have the form of a release and are none.
    pub strays: Vec<Stray>,
}

impl Status {
    /// The new tags that no line can take.
    pub fn refused(&self) -> Vec<String> {
        self.tags.iter().filter_map(|t| t.error.clone()).collect()
    }
}

#[derive(Debug, Serialize)]
pub struct Line {
    pub name: String,
    pub head: Option<String>,
    /// The ref the head was read from.
    pub from: Option<String>,
    pub release: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Tag {
    pub tag: String,
    pub commit: String,
    pub new: bool,
    /// Never released, and older than what `next` released since: not offered any more.
    pub passed_over: bool,
    /// The line a new tag belongs to.
    pub line: Option<String>,
    pub next_build: u64,
    /// Why a new tag has no line.
    pub error: Option<String>,
}

pub fn status(fork: &Fork, config: &Config) -> Result<Status> {
    let releases = fork.releases(config)?;
    let state = State::read(fork, config, &releases)?;
    let line = |l: &LineState| Line {
        name: l.name.clone(),
        head: l.head.as_ref().map(|h| h.commit.clone()),
        from: l.head.as_ref().map(|h| h.from.clone()),
        release: l.release.as_ref().map(|r| r.name.clone()),
    };
    let mut tags = Vec::new();
    for (tag, commit) in fork.upstream_tags(config)? {
        let (on, error) = match state.line_of_new(fork, config, &releases, &tag, &commit) {
            Ok(on) => (on.map(str::to_string), None),
            Err(e @ Error::NotContinuation(_)) => (None, Some(e.to_string())),
            Err(e) => return Err(e),
        };
        let next_build = match &on {
            Some(line) => fork.next_build(&state.config_of(fork, line)?, &releases, &tag),
            None => fork.next_build(config, &releases, &tag),
        };
        tags.push(Tag {
            passed_over: state.passed_over(config, &releases, &tag)?,
            next_build,
            new: on.is_some() || error.is_some(),
            line: on,
            error,
            tag,
            commit,
        });
    }
    Ok(Status {
        fork: config.name.clone(),
        lines: vec![line(&state.main), line(&state.next)],
        tags,
        strays: releases.strays,
    })
}

impl Status {
    pub fn text(&self) -> String {
        let mut out = format!("fork {}\n", self.fork);
        for line in &self.lines {
            let _ = match (&line.head, &line.from) {
                (Some(head), Some(from)) => writeln!(
                    out,
                    "line {}: {} at {} ({from})",
                    line.name,
                    line.release.as_deref().unwrap_or("no release yet"),
                    short(head)
                ),
                _ => writeln!(out, "line {}: does not exist", line.name),
            };
        }
        let known: Vec<&str> = self.tags.iter().map(|t| t.tag.as_str()).collect();
        let _ = writeln!(out, "upstream tags ({}): {}", known.len(), known.join(" "));
        for stray in &self.strays {
            let _ = writeln!(out, "stray tag {}: {}", stray.name, stray.reason);
        }
        if self.lines.first().is_some_and(|l| l.release.is_none()) {
            out.push_str("no release yet: use adopt\n");
        } else if !self.tags.iter().any(|t| t.new) {
            out.push_str("no new tag\n");
        }
        for tag in self.tags.iter().filter(|t| t.new) {
            if let Some(error) = &tag.error {
                let _ = writeln!(out, "new {} -> no line: {error}", tag.tag);
                continue;
            }
            let _ = writeln!(
                out,
                "new {} -> line {}, next build {}-arf-{}",
                tag.tag,
                tag.line.as_deref().unwrap_or("-"),
                tag.tag,
                tag.next_build
            );
        }
        let passed: Vec<&str> = self
            .tags
            .iter()
            .filter(|t| t.passed_over)
            .map(|t| t.tag.as_str())
            .collect();
        if !passed.is_empty() {
            let _ = writeln!(out, "passed over: {}", passed.join(" "));
        }
        out
    }
}
