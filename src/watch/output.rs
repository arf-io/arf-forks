//! What a pass saw and would do, for a person and as JSON.

use crate::watch::classify::{Class, Stage};
use crate::watch::text::one_line;
use serde::Serialize;
use std::fmt::Write;

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub dry_run: bool,
    pub watermark: String,
    /// Repositories listed.
    pub repositories: usize,
    pub runs: Vec<RunLine>,
    /// Completed runs that are no failure and are not listed.
    pub other_runs: usize,
    pub jobs: Vec<JobLine>,
    /// Jobs left without a brief because of `service.max_briefs`.
    pub left_out: usize,
    pub notes: Vec<String>,
    /// What could not be read. The rest of the pass is still here.
    pub errors: Vec<String>,
    /// Requests made of GitHub.
    pub requests: u64,
    /// The jobs whose brief is complete here: what [`crate::watch::pass::settle`] records once
    /// this report has been written out.
    #[serde(skip)]
    pub briefed: Vec<i64>,
}

#[derive(Debug, Serialize)]
pub struct RunLine {
    pub repository: String,
    pub workflow: String,
    pub run: u64,
    pub head_commit: String,
    pub branch: Option<String>,
    pub tag: Option<String>,
    pub conclusion: Option<String>,
    pub class: Option<Class>,
    pub skipped: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct JobLine {
    pub job: i64,
    pub key: String,
    pub class: Class,
    pub repository: String,
    pub run: u64,
    pub tag: Option<String>,
    pub line: Option<String>,
    pub failed: Option<Stage>,
    /// Whether this pass would begin it, within the caps.
    pub starts: bool,
    /// Why not, when the caps keep it waiting.
    pub waits: Option<String>,
    /// What would be done with it.
    pub next: String,
    pub brief: String,
}

impl Report {
    pub fn text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "DRY RUN: nothing is changed or launched. Watermark {}.",
            self.watermark
        );
        if !self.runs.is_empty() {
            let mut rows = vec![[
                "REPOSITORY".to_string(),
                "WORKFLOW".into(),
                "RUN".into(),
                "CLASS OR WHY SKIPPED".into(),
            ]];
            for run in &self.runs {
                let judged = match (&run.skipped, run.class) {
                    (Some(why), _) => format!("skipped: {why}"),
                    (None, Some(class)) => class.name().into(),
                    (None, None) => "-".into(),
                };
                rows.push([
                    one_line(&run.repository, 100),
                    one_line(&run.workflow, 40),
                    run.run.to_string(),
                    judged,
                ]);
            }
            let width = |column: usize| {
                rows.iter()
                    .map(|r| r[column].chars().count())
                    .max()
                    .unwrap_or(0)
            };
            let (a, b, c) = (width(0), width(1), width(2));
            out.push('\n');
            for [repository, workflow, run, judged] in &rows {
                let _ = writeln!(out, "{repository:<a$}  {workflow:<b$}  {run:<c$}  {judged}");
            }
        }
        for job in &self.jobs {
            let _ = writeln!(out, "\nJOB {}: {}", job.job, job.key);
            let _ = writeln!(
                out,
                "class: {}   repository: {}   run: {}",
                job.class.name(),
                job.repository,
                job.run
            );
            let start = match (&job.waits, job.starts) {
                (Some(why), _) => format!("waits: {why}"),
                (None, true) => "would start now".into(),
                (None, false) => "nothing would be started".into(),
            };
            let _ = writeln!(out, "next: {} ({start})", job.next);
            let _ = writeln!(out, "brief:");
            for line in job.brief.lines() {
                let _ = writeln!(out, "  | {line}");
            }
        }
        out.push('\n');
        for note in &self.notes {
            let _ = writeln!(out, "note: {}", one_line(note, 500));
        }
        for error in &self.errors {
            let _ = writeln!(out, "error: {}", one_line(error, 500));
        }
        let _ = writeln!(
            out,
            "{} repositories, {} runs listed, {} other runs, {} jobs, {} would start, {} requests",
            self.repositories,
            self.runs.len(),
            self.other_runs,
            self.jobs.len(),
            self.jobs.iter().filter(|j| j.starts).count(),
            self.requests
        );
        out
    }
}
