//! What a run is (`docs/watcher.md` 5.4) and why one is passed over (5.5).

use crate::config::{parse_release, Config};
use crate::watch::github::{Job, Run};
use serde::Serialize;
use std::collections::BTreeSet;

/// The workflow of a fork whose runs take upstream's tags.
pub const TAKE_UPSTREAM: &str = ".github/workflows/arf-take-upstream.yml";
/// The service's own branches.
pub const OWN_BRANCHES: &str = "arf-merge/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Class {
    UpstreamMerge,
    UpstreamClean,
    OwnCi,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::UpstreamMerge => "upstream-merge",
            Class::UpstreamClean => "upstream-clean",
            Class::OwnCi => "own-ci",
        }
    }
}

/// What is known of a repository when its runs are judged.
pub struct Facts<'a> {
    pub id: u64,
    pub default_branch: &'a str,
    pub fork: Fork<'a>,
}

pub enum Fork<'a> {
    /// Not a registered fork.
    No,
    /// A `[[repo]]` with `enabled = false`, whatever its role.
    Held,
    /// Registered, and its `arf/fork.toml` cannot be used.
    Unreadable,
    Registered {
        config: &'a Config,
        /// The upstream tags that have a release.
        released: &'a BTreeSet<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Succeeded, was cancelled or waits for a person: nothing to say about it.
    NotAFailure,
    Skip(String),
    Job {
        class: Class,
        tag: Option<String>,
        /// What may make one job only.
        key: String,
    },
}

pub fn failed(conclusion: Option<&str>) -> bool {
    matches!(
        conclusion,
        Some("failure" | "timed_out" | "startup_failure")
    )
}

/// Whether a run is one the service takes upstream's tags from (8): selected by the workflow's
/// file, the event, the branch and the repository, never by the run's name.
pub fn takes_upstream(run: &Run, facts: &Facts) -> bool {
    run.workflow_path() == TAKE_UPSTREAM
        && matches!(run.event.as_str(), "workflow_dispatch" | "schedule")
        && run.head_branch.as_deref() == Some(facts.default_branch)
        && run.head_repository.as_ref().map(|r| r.id) == Some(facts.id)
}

/// The one upstream tag a run's name holds. Two different ones are as good as none.
pub fn tag_in(title: &str, config: &Config) -> Option<String> {
    let mut found: BTreeSet<&str> = BTreeSet::new();
    for word in title.split(|c: char| !(c.is_ascii_alphanumeric() || "._-+".contains(c))) {
        let word = word.trim_matches(['.', '-']);
        if config.is_upstream_tag(word) {
            found.insert(word);
        }
    }
    match found.len() {
        1 => found.first().map(|t| t.to_string()),
        _ => None,
    }
}

fn skip(why: &str) -> Verdict {
    Verdict::Skip(why.into())
}

/// Judge `run`, one of `all` the runs of its repository.
pub fn classify(run: &Run, all: &[Run], facts: &Facts, watermark: &str) -> Verdict {
    let conclusion = run.conclusion.as_deref();
    let take = matches!(facts.fork, Fork::Registered { .. }) && takes_upstream(run, facts);
    let succeeded = conclusion == Some("success");
    if !failed(conclusion) && !(take && succeeded) {
        return Verdict::NotAFailure;
    }
    if run.created_at.as_str() < watermark {
        return skip("older than the watermark");
    }
    match facts.fork {
        Fork::Held => return skip("the repository is held back (enabled = false)"),
        Fork::Unreadable => return skip("the fork's arf/fork.toml cannot be used"),
        Fork::No | Fork::Registered { .. } => {}
    }
    if run.head_repository.as_ref().map(|r| r.id) != Some(facts.id) {
        return skip("ran another repository's code (a pull request)");
    }
    if run
        .head_branch
        .as_deref()
        .is_some_and(|b| b.starts_with(OWN_BRANCHES))
    {
        return skip("on a branch of the service's own");
    }
    if let (true, Fork::Registered { config, released }) = (take, &facts.fork) {
        let tag = tag_in(&run.display_title, config);
        match &tag {
            Some(tag) if released.contains(tag) => return skip("the tag already has a release"),
            None if succeeded => return skip("succeeded and names no upstream tag"),
            _ => {}
        }
        let what = tag
            .clone()
            .unwrap_or_else(|| format!("unknown@{}", run.head_sha));
        return Verdict::Job {
            class: if succeeded {
                Class::UpstreamClean
            } else {
                Class::UpstreamMerge
            },
            key: format!("upstream/{}/{}/{what}", facts.id, run.workflow_id),
            tag,
        };
    }
    let mended = all.iter().any(|other| {
        other.workflow_id == run.workflow_id
            && other.head_branch == run.head_branch
            && other.event == run.event
            && other.conclusion.as_deref() == Some("success")
            && other.head_repository.as_ref().map(|r| r.id) == Some(facts.id)
            && other.created_at > run.created_at
    });
    if mended {
        return skip("a later run of this workflow on this branch for this event succeeded");
    }
    Verdict::Job {
        class: Class::OwnCi,
        key: format!("own-ci/{}/{}/{}", facts.id, run.workflow_id, run.head_sha),
        tag: None,
    }
}

/// One entry of a fork's change log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Released {
    pub release: String,
    pub tag: String,
    pub patches: Option<u32>,
}

/// The releases that `ARF-README.md` lists, the newest first.
pub fn releases(readme: &str) -> Vec<Released> {
    readme
        .lines()
        .skip_while(|l| l.trim() != crate::compose::MARKER)
        .filter_map(|line| {
            let (release, rest) = line.strip_prefix("- **")?.split_once("**")?;
            let (tag, _) = parse_release(release)?;
            let patches = rest
                .split_once("; ")
                .and_then(|(_, r)| r.split_once(" patch"))
                .and_then(|(n, _)| n.parse().ok());
            Some(Released {
                release: release.into(),
                tag: tag.into(),
                patches,
            })
        })
        .collect()
}

/// The step of a take-upstream run that failed (5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Replay,
    Compose,
    Build,
    Test,
    BuildOrTest,
    NoStepRan,
    Unknown,
}

impl Stage {
    /// What the brief says failed.
    pub fn name(self) -> &'static str {
        match self {
            Stage::Replay => "replay",
            Stage::Compose => "compose",
            Stage::Build => "build",
            Stage::Test => "test",
            Stage::BuildOrTest => "build or test",
            Stage::NoStepRan | Stage::Unknown => "unknown",
        }
    }
}

/// Where a run failed: the job whose log tells, and the names of the job and the step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub job: Option<u64>,
    pub job_name: Option<String>,
    pub step: Option<String>,
    pub stage: Stage,
    /// How the job ended, when it is not one that failed: no job had.
    pub instead: Option<&'static str>,
}

fn stage_of(step: &str) -> Stage {
    let step = step.to_lowercase();
    let words: Vec<&str> = step.split(|c: char| !c.is_alphanumeric()).collect();
    // Whole words: `latest` is no test and `prebuild` no build.
    let has = |word: &str| words.contains(&word);
    match () {
        () if has("replay") => Stage::Replay,
        () if has("compose") => Stage::Compose,
        () if has("build") && (has("test") || has("tests")) => Stage::BuildOrTest,
        () if has("test") || has("tests") => Stage::Test,
        () if has("build") => Stage::Build,
        () => Stage::Unknown,
    }
}

pub fn failure(jobs: &[Job]) -> Failure {
    let ended_as = |how: &[&str]| {
        jobs.iter()
            .find(|j| j.conclusion.as_deref().is_some_and(|c| how.contains(&c)))
    };
    // GitHub marks a job that ran out of time `timed_out` or `cancelled`, in a run that failed.
    let mut instead = None;
    let job = ended_as(&["failure", "startup_failure"]).or_else(|| {
        ["timed_out", "cancelled"].into_iter().find_map(|how| {
            let job = ended_as(&[how])?;
            instead = Some(how);
            Some(job)
        })
    });
    let step = job.and_then(|j| {
        let ended = |how: &str| {
            j.steps
                .iter()
                .find(|s| s.conclusion.as_deref() == Some(how))
        };
        // A job that ran out of time leaves its step cancelled.
        ended("failure")
            .or_else(|| ended("timed_out"))
            .or_else(|| ended("cancelled"))
    });
    let stage = if jobs.iter().all(|j| j.steps.is_empty()) {
        Stage::NoStepRan
    } else {
        step.map_or(Stage::Unknown, |s| stage_of(&s.name))
    };
    Failure {
        job: job.map(|j| j.id),
        job_name: job.map(|j| j.name.clone()),
        step: step.map(|s| s.name.clone()),
        stage,
        instead,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::github::{RepositoryRef, Step};

    const MARK: &str = "2026-12-01T00:00:00Z";

    fn config() -> Config {
        Config::parse(
            br#"
[fork]
name = "widget"
[upstream]
url = "https://upstream.example/widget.git"
tags = '^v?\d+(\.\d+)+$'
series = '^v?(\d+)\.'
[lines]
main = "main"
next = "next"
[identity]
name = "Some Name"
email = "name@example.org"
[owned]
paths = ["ARF-README.md", "arf/"]
"#,
        )
        .unwrap()
    }

    fn run(conclusion: &str) -> Run {
        Run {
            id: 1,
            name: Some("Take upstream".into()),
            path: TAKE_UPSTREAM.into(),
            head_branch: Some("main".into()),
            head_sha: "abc".into(),
            event: "workflow_dispatch".into(),
            conclusion: Some(conclusion.into()),
            workflow_id: 7,
            created_at: "2026-12-10T00:00:00Z".into(),
            display_title: "Take upstream 51.3".into(),
            head_repository: Some(RepositoryRef { id: 5 }),
        }
    }

    fn judged(run: &Run, all: &[Run], released: &[&str]) -> Verdict {
        let config = config();
        let released = released.iter().map(|s| s.to_string()).collect();
        let facts = Facts {
            id: 5,
            default_branch: "main",
            fork: Fork::Registered {
                config: &config,
                released: &released,
            },
        };
        classify(run, all, &facts, MARK)
    }

    fn class_of(verdict: Verdict) -> Class {
        match verdict {
            Verdict::Job { class, .. } => class,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_failed_take_upstream_run_is_a_merge_and_a_good_one_is_clean() {
        let failed = run("failure");
        assert_eq!(
            judged(&failed, &[], &[]),
            Verdict::Job {
                class: Class::UpstreamMerge,
                tag: Some("51.3".into()),
                key: "upstream/5/7/51.3".into()
            }
        );
        assert_eq!(
            class_of(judged(&run("success"), &[], &[])),
            Class::UpstreamClean
        );
        assert_eq!(judged(&run("cancelled"), &[], &[]), Verdict::NotAFailure);
    }

    #[test]
    fn only_the_workflow_event_branch_and_repository_of_8_take_upstream() {
        for change in [
            |r: &mut Run| r.path = ".github/workflows/ci.yml".into(),
            |r: &mut Run| r.event = "push".into(),
            |r: &mut Run| r.head_branch = Some("topic".into()),
        ] {
            let mut failed = run("failure");
            change(&mut failed);
            assert_eq!(class_of(judged(&failed, &[], &[])), Class::OwnCi);
            let mut good = run("success");
            change(&mut good);
            assert_eq!(judged(&good, &[], &[]), Verdict::NotAFailure);
        }
        let mut foreign = run("failure");
        foreign.head_repository = Some(RepositoryRef { id: 6 });
        assert!(matches!(judged(&foreign, &[], &[]), Verdict::Skip(_)));
        foreign.head_repository = None;
        assert!(matches!(judged(&foreign, &[], &[]), Verdict::Skip(_)));
    }

    #[test]
    fn what_is_skipped_and_why() {
        let why = |verdict: Verdict| match verdict {
            Verdict::Skip(why) => why,
            other => panic!("{other:?}"),
        };
        let mut old = run("failure");
        old.created_at = "2026-11-30T23:59:59Z".into();
        assert!(why(judged(&old, &[], &[])).contains("watermark"));
        old.created_at = MARK.into();
        assert_eq!(class_of(judged(&old, &[], &[])), Class::UpstreamMerge);
        assert!(why(judged(&run("failure"), &[], &["51.3"])).contains("release"));
        let mut own = run("failure");
        own.head_branch = Some("arf-merge/51.3-1-1".into());
        assert!(why(judged(&own, &[], &[])).contains("own"));
    }

    #[test]
    fn a_run_and_a_job_that_failed_at_startup_count_as_failed() {
        let mut failed = run("startup_failure");
        failed.path = ".github/workflows/ci.yml".into();
        assert_eq!(class_of(judged(&failed, &[], &[])), Class::OwnCi);
        let job = |id, conclusion: &str| Job {
            id,
            name: "j".into(),
            conclusion: Some(conclusion.into()),
            steps: vec![],
        };
        let found = failure(&[job(1, "timed_out"), job(2, "startup_failure")]);
        assert_eq!(found.job, Some(2));
        assert_eq!(found.instead, None);
    }

    #[test]
    fn a_later_success_mends_an_own_failure() {
        let mut failed = run("failure");
        failed.path = ".github/workflows/ci.yml".into();
        let mut later = failed.clone();
        later.conclusion = Some("success".into());
        later.created_at = "2026-12-11T00:00:00Z".into();
        assert!(matches!(
            judged(&failed, &[later.clone()], &[]),
            Verdict::Skip(_)
        ));
        // A success for another event ran other jobs, on another state of the branch.
        let mut scheduled = later.clone();
        scheduled.event = "schedule".into();
        assert_eq!(class_of(judged(&failed, &[scheduled], &[])), Class::OwnCi);
        later.head_branch = Some("other".into());
        assert_eq!(class_of(judged(&failed, &[later], &[])), Class::OwnCi);
    }

    #[test]
    fn a_tag_is_taken_from_a_name_only_when_it_is_the_one() {
        let c = config();
        assert_eq!(
            tag_in("Take upstream v0.1.17.", &c).as_deref(),
            Some("v0.1.17")
        );
        assert_eq!(tag_in("(51.3) again 51.3", &c).as_deref(), Some("51.3"));
        assert_eq!(tag_in("from 51.2 to 51.3", &c), None);
        assert_eq!(tag_in("Take upstream", &c), None);
        assert_eq!(tag_in("51.3-arf-1", &c), None);
    }

    #[test]
    fn the_change_log_lists_the_releases() {
        let readme = "- **9.9-arf-1** (x): above the marker\n<!-- arf:changelog -->\n\
- **51.2-arf-3** (2026-12-01): upstream 51.2; 6 patches, replayed\n\
- **51.1-arf-1** (2026-11-01): upstream 51.1; 1 patch\n- **not a release** ()\n";
        let found = releases(readme);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].release, "51.2-arf-3");
        assert_eq!(found[0].patches, Some(6));
        assert_eq!(found[1].patches, Some(1));
    }

    #[test]
    fn with_no_failed_job_a_timed_out_one_is_taken_and_then_a_cancelled_one() {
        let of = |id: u64, conclusion: &str| Job {
            id,
            name: "j".into(),
            conclusion: Some(conclusion.into()),
            steps: Vec::new(),
        };
        for (jobs, taken) in [
            (vec![of(1, "success"), of(2, "cancelled")], Some(2)),
            (vec![of(1, "cancelled"), of(2, "timed_out")], Some(2)),
            (vec![of(1, "timed_out"), of(2, "failure")], Some(2)),
            (vec![of(1, "cancelled"), of(2, "cancelled")], Some(1)),
            (vec![of(1, "success"), of(2, "skipped")], None),
        ] {
            assert_eq!(failure(&jobs).job, taken, "{jobs:?}");
        }
    }

    #[test]
    fn the_stage_comes_from_the_failed_step() {
        let job = |steps: &[(&str, &str)]| Job {
            id: 1,
            name: "j".into(),
            conclusion: Some("failure".into()),
            steps: steps
                .iter()
                .map(|(n, c)| Step {
                    name: n.to_string(),
                    conclusion: Some(c.to_string()),
                })
                .collect(),
        };
        for (name, stage) in [
            ("Replay the series", Stage::Replay),
            ("Compose", Stage::Compose),
            ("Build", Stage::Build),
            ("Run the tests", Stage::Test),
            ("Build and test", Stage::BuildOrTest),
            ("Set up job", Stage::Unknown),
            ("Install latest toolchain", Stage::Unknown),
            ("Build latest", Stage::Build),
            ("Prebuild the image", Stage::Unknown),
            ("Unit tests", Stage::Test),
            ("build-and-test", Stage::BuildOrTest),
            ("Run test_suite", Stage::Test),
            ("Attest the result", Stage::Unknown),
        ] {
            let found = failure(&[job(&[("ok", "success"), (name, "failure")])]);
            assert_eq!(found.stage, stage, "{name}");
        }
        assert_eq!(failure(&[]).stage, Stage::NoStepRan);
        assert_eq!(failure(&[job(&[])]).stage, Stage::NoStepRan);
    }
}
