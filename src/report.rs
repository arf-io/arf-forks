//! What `candidate` and `adopt` did, for people and for programs.

use crate::error::{Conflict, Error};
use crate::replay::{Dropped, Recommitted, SeriesCommit};
use serde::Serialize;
use std::fmt::Write;

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub tag: String,
    pub build: Option<u64>,
    pub release: Option<String>,
    pub line: Option<String>,
    /// The commit of the upstream tag.
    pub upstream: Option<String>,
    /// The series head, `S`.
    pub series: Option<String>,
    /// The first parent, `P1`.
    pub head: Option<String>,
    /// The release commit, `M`.
    pub commit: Option<String>,
    pub tree: Option<String>,
    pub date: i64,
    pub previous: Option<String>,
    pub commits: Vec<SeriesCommit>,
    pub dropped: Vec<Dropped>,
    /// With `--recommit`: the commits handed in and what they became.
    pub recommitted: Vec<Recommitted>,
    pub failure: Option<Failure>,
}

#[derive(Debug, Serialize)]
pub struct Failure {
    pub kind: String,
    pub message: String,
    pub conflict: Option<Conflict>,
    pub paths: Vec<String>,
}

impl Report {
    pub fn fail(&mut self, error: &Error) {
        let (conflict, paths) = match error {
            Error::Conflict(c) => (Some(c.clone()), c.files.clone()),
            Error::Collision(paths) | Error::OwnedInSeries { paths, .. } => (None, paths.clone()),
            _ => (None, Vec::new()),
        };
        self.failure = Some(Failure {
            kind: error.kind().to_string(),
            message: error.to_string(),
            conflict,
            paths,
        });
    }

    /// The short readable form.
    pub fn text(&self) -> String {
        let dash = "-";
        let id = |id: &Option<String>| id.as_deref().map_or(dash.to_string(), short);
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{} on {}: upstream {} {}",
            self.release.as_deref().unwrap_or(&self.tag),
            self.line.as_deref().unwrap_or(dash),
            self.tag,
            id(&self.upstream),
        );
        if let Some(failure) = &self.failure {
            let _ = writeln!(out, "failed ({}): {}", failure.kind, failure.message);
        } else {
            let _ = writeln!(
                out,
                "release commit {} (first parent {}, series {}), previous {}",
                id(&self.commit),
                id(&self.head),
                id(&self.series),
                self.previous.as_deref().unwrap_or("none"),
            );
        }
        for c in &self.commits {
            let mark = if c.changed { "changed" } else { "same   " };
            let _ = writeln!(out, "  {mark} {} {}", short(&c.new), c.subject);
        }
        for r in &self.recommitted {
            let _ = writeln!(out, "  recommitted {} -> {}", short(&r.old), short(&r.new));
        }
        for d in &self.dropped {
            let _ = writeln!(out, "  dropped {} {}", short(&d.old), d.subject);
        }
        out
    }
}

pub fn short(id: &str) -> String {
    id.chars().take(12).collect()
}
