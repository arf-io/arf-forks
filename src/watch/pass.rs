//! One pass of the watch duty (`docs/watcher.md` 5.2) as far as stage 1 goes: list, read the
//! runs, classify, make jobs, and say what would be done. It only reads from GitHub.

use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::watch::brief;
use crate::watch::classify::{self, Class, Failure, Fork, Released, Stage, Verdict};
use crate::watch::github::{self, GitHub, Repository, Run};
use crate::watch::output::{JobLine, Report, RunLine};
use crate::watch::settings::{self, Coverage, OwnCi, Role, Settings};
use crate::watch::state::{Added, JobRecord, RunRecord, Store};
use crate::watch::text::one_line;
use std::collections::{BTreeMap, BTreeSet};

pub type Marker<'a> = dyn FnMut() -> Result<String> + 'a;

/// A time as GitHub writes it.
pub fn utc(seconds: i64) -> String {
    let rest = seconds.rem_euclid(86_400);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        crate::compose::day(seconds),
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// A registered fork as its own files describe it.
struct ForkFiles {
    config: Config,
    main: Vec<Released>,
    next: Vec<Released>,
    released: BTreeSet<String>,
}

struct Repo<'s> {
    github: Repository,
    entry: Option<&'s settings::Repo>,
    files: Option<ForkFiles>,
}

struct Pending {
    repo: usize,
    run: Run,
    job: i64,
    key: String,
    class: Class,
    tag: Option<String>,
}

fn entry<'s>(settings: &'s Settings, name: &str) -> Option<&'s settings::Repo> {
    settings
        .repos
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(name))
}

/// Every repository of the configured owners, each once, with its registration.
fn list<'s>(
    settings: &'s Settings,
    github: &dyn GitHub,
    store: &Store,
    report: &mut Report,
) -> Result<Vec<Repo<'s>>> {
    let mut found = BTreeMap::new();
    for owner in &settings.github.owners {
        let (repositories, cut) = github::repositories(github, owner)?;
        if cut {
            report.errors.push(format!(
                "the list of {owner}'s repositories is cut: there are more"
            ));
        }
        for repository in repositories {
            found.insert(repository.id, repository);
        }
    }
    let listed: BTreeSet<String> = found
        .values()
        .map(|r| r.full_name.to_ascii_lowercase())
        .collect();
    let mut repos = Vec::new();
    for repository in found.into_values() {
        let named = entry(settings, &repository.full_name);
        let seen = store.see_repo(
            repository.id,
            &repository.full_name,
            named.map(|e| e.name.as_str()),
        )?;
        // Registration follows the id: a renamed repository keeps its entry, unless another
        // repository has the old name now. The entry is that one's.
        let kept = seen
            .registered
            .as_deref()
            .filter(|n| !listed.contains(&n.to_ascii_lowercase()));
        let entry = named.or_else(|| kept.and_then(|n| entry(settings, n)));
        if let Some(old) = seen.renamed_from {
            report.notes.push(format!(
                "repository {} was renamed from {old} to {}; its record is kept",
                repository.id, repository.full_name
            ));
        }
        repos.push(Repo {
            github: repository,
            entry,
            files: None,
        });
    }
    for registered in &settings.repos {
        if !repos
            .iter()
            .any(|r| r.entry.is_some_and(|e| e.name == registered.name))
        {
            report.notes.push(format!(
                "registered repository {} is not among those listed",
                registered.name
            ));
        }
    }
    repos.sort_by(|a, b| a.github.full_name.cmp(&b.github.full_name));
    report.repositories = repos.len();
    Ok(repos)
}

enum Read {
    /// No `arf/fork.toml` to be had.
    NoFile,
    Refused(String),
    Files(Box<ForkFiles>),
}

fn fork_files(github: &dyn GitHub, repo: &Repository) -> Result<Read> {
    let name = &repo.full_name;
    let Some(text) = github::file(github, name, config::PATH, &repo.default_branch)? else {
        return Ok(Read::NoFile);
    };
    let config = match Config::parse(&text) {
        Ok(config) => config,
        Err(e) => return Ok(Read::Refused(e.to_string())),
    };
    let log = |line: &str| -> Result<Vec<Released>> {
        Ok(github::file(github, name, config::README, line)?
            .map(|readme| classify::releases(&String::from_utf8_lossy(&readme)))
            .unwrap_or_default()
            .into_iter()
            .filter(|r| config.is_upstream_tag(&r.tag))
            .collect())
    };
    let (main, next) = (log(&config.lines.main)?, log(&config.lines.next)?);
    let released = main.iter().chain(&next).map(|r| r.tag.clone()).collect();
    Ok(Read::Files(Box::new(ForkFiles {
        config,
        main,
        next,
        released,
    })))
}

/// The runs of one repository, judged; a job is made for each key that has none.
fn judge(
    index: usize,
    repo: &mut Repo,
    github: &dyn GitHub,
    store: &mut Store,
    watermark: &str,
    now: &str,
    report: &mut Report,
) -> Result<Vec<Pending>> {
    let name = repo.github.full_name.clone();
    if repo.github.archived || repo.github.disabled {
        return Ok(Vec::new());
    }
    let github::Runs {
        mut runs,
        cut,
        unread: bad,
    } = github::runs(github, &name, watermark)?;
    report
        .errors
        .extend(bad.iter().map(|why| format!("{name}: {why}")));
    if cut {
        report
            .errors
            .push(format!("the runs of {name} are cut: there are more"));
    }
    if runs.is_empty() {
        return Ok(Vec::new());
    }
    // The newest first, so that it is the one that makes the job of a key.
    runs.sort_by(|a, b| (&b.created_at, b.id).cmp(&(&a.created_at, a.id)));
    runs.dedup_by_key(|r| r.id);

    let registered = repo.entry.filter(|e| e.role == Role::Fork);
    let mut unreadable = false;
    if registered.is_some_and(|e| e.enabled) {
        // Without its file a fork is not known to be anything else: a token without access
        // to contents gets the same answer. Its runs are never those of an ordinary repository.
        let why = match fork_files(github, &repo.github)? {
            Read::Files(files) => {
                if let Err(why) = brief::owned_list(files.config.owned.patterns()) {
                    report.errors.push(format!(
                        "{name}: {why}; its briefs say the owned paths are unknown"
                    ));
                }
                repo.files = Some(*files);
                None
            }
            Read::NoFile => Some(format!(
                "registered as a fork, and no {} can be read on its default branch",
                config::PATH
            )),
            Read::Refused(why) => Some(why),
        };
        if let Some(why) = why {
            unreadable = true;
            report.errors.push(format!("{name}: {why}"));
        }
    }
    let fork = match (registered, &repo.files) {
        _ if repo.entry.is_some_and(|e| !e.enabled) => Fork::Held,
        _ if unreadable => Fork::Unreadable,
        (_, Some(files)) => Fork::Registered {
            config: &files.config,
            released: &files.released,
        },
        _ => Fork::No,
    };
    let facts = classify::Facts {
        id: repo.github.id,
        default_branch: &repo.github.default_branch,
        fork,
    };

    let mut pending = Vec::new();
    // The keys that a newer run of this pass has taken.
    let mut taken = BTreeMap::new();
    for run in &runs {
        let mut verdict = classify::classify(run, &runs, &facts, watermark);
        // 5.6: a fork with no release yet is never acted on.
        if matches!(&verdict, Verdict::Job { class, .. } if *class != Class::OwnCi)
            && repo.files.as_ref().is_some_and(|f| f.main.is_empty())
        {
            verdict = Verdict::Skip("the fork has no release yet".into());
        }
        // A run passed over for its key's job leaves a row that is there as it is.
        let mut had_job = false;
        let (class, tag, skipped) = match verdict {
            Verdict::NotAFailure => {
                report.other_runs += 1;
                continue;
            }
            Verdict::Skip(why) => (None, None, Some(why)),
            Verdict::Job { class, tag, key } => {
                let added = match taken.get(&key) {
                    Some(&job) => Added::Existing(job),
                    None => store.add_job(
                        &JobRecord {
                            key: &key,
                            class: class.name(),
                            repository: repo.github.id,
                            tag: tag.as_deref(),
                            reason: &format!("run {}", run.id),
                        },
                        now,
                    )?,
                };
                match added {
                    Added::New(job) | Added::Pending(job) => {
                        taken.insert(key.clone(), job);
                        pending.push(Pending {
                            repo: index,
                            run: run.clone(),
                            job,
                            key,
                            class,
                            tag: tag.clone(),
                        });
                        (Some(class), tag, None)
                    }
                    Added::Existing(job) => {
                        had_job = true;
                        (
                            Some(class),
                            tag,
                            Some(format!("job {job} already has this key")),
                        )
                    }
                }
            }
        };
        let record = RunRecord {
            repository: repo.github.id,
            workflow: run.workflow_path(),
            run: run.id,
            head: &run.head_sha,
            branch: run.head_branch.as_deref(),
            tag: tag.as_deref(),
            conclusion: run.conclusion.as_deref(),
            class: class.map(Class::name),
            skipped: skipped.as_deref(),
        };
        if had_job {
            store.record_new_run(&record)?;
        } else {
            store.record_run(&record)?;
        }
        report.runs.push(RunLine {
            repository: name.clone(),
            workflow: one_line(run.workflow_name(), 100),
            run: run.id,
            head_commit: run.head_sha.clone(),
            branch: run.head_branch.as_deref().map(|b| one_line(b, 200)),
            tag,
            conclusion: run.conclusion.clone(),
            class,
            skipped,
        });
    }
    Ok(pending)
}

/// What a job takes of the caps of 5.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    Nothing,
    Job,
    Agent,
}

fn next(
    class: Class,
    stage: Option<Stage>,
    tag: Option<&str>,
    own_ci: OwnCi,
) -> (Need, &'static str) {
    match (class, stage) {
        (Class::OwnCi, _) if own_ci == OwnCi::Report => {
            (Need::Nothing, "record and report it; no agent is launched")
        }
        (Class::OwnCi, _) => (
            Need::Agent,
            "launch an agent, open a pull request from its branch and stop",
        ),
        _ if tag.is_none() => (Need::Nothing, "hold: the run names no upstream tag"),
        (Class::UpstreamClean, _) => (Need::Job, "replay, build and test here, without an agent"),
        (Class::UpstreamMerge, Some(Stage::NoStepRan)) => (
            Need::Job,
            "no step ran: dispatch the workflow once more, then hold",
        ),
        (Class::UpstreamMerge, Some(Stage::Replay)) => {
            (Need::Agent, "replay here; on a conflict launch an agent")
        }
        (Class::UpstreamMerge, Some(Stage::Compose)) => (
            Need::Job,
            "replay here; hold if the program refuses the release again",
        ),
        (Class::UpstreamMerge, Some(Stage::Build | Stage::Test | Stage::BuildOrTest)) => (
            Need::Agent,
            "replay, build and test here again; launch an agent only if it fails again",
        ),
        (Class::UpstreamMerge, _) => (
            Need::Agent,
            "replay, build and test here; launch an agent if that fails",
        ),
    }
}

/// The caps of 5.5 as one pass meets them. A dry run stores no launch: it uses none.
struct Caps {
    jobs: u32,
    launches: u32,
    busy: BTreeSet<u64>,
}

impl Caps {
    /// Why a job has to wait; `None` when it may start, and it is then counted.
    fn take(&mut self, settings: &Settings, repo: u64, need: Need) -> Option<String> {
        let s = &settings.service;
        if s.attempts == 0 {
            return Some("the attempt budget of a key is 0".into());
        }
        if self.busy.contains(&repo) {
            return Some("the repository has an active job".into());
        }
        if self.jobs >= s.max_jobs {
            return Some(format!("max_jobs = {} are active", s.max_jobs));
        }
        if need == Need::Agent {
            if self.launches >= s.daily_agent_launches {
                return Some(format!(
                    "daily_agent_launches = {} are used",
                    s.daily_agent_launches
                ));
            }
            self.launches += 1;
        }
        self.jobs += 1;
        self.busy.insert(repo);
        None
    }
}

/// The log of the job that failed, or why there is none.
fn log_of(
    github: &dyn GitHub,
    repo: &str,
    failure: &Failure,
    limit: usize,
    report: &mut Report,
) -> String {
    let Some(job) = failure.job else {
        return "(no job failed, so there is no log)".into();
    };
    // More than is kept: what is taken out of it makes it shorter.
    let read = limit.saturating_mul(2).saturating_add(4096);
    match github::log_tail(github, repo, job, read) {
        Ok(Some(log)) if !log.is_empty() => {
            // A log as long as what was asked for is one that was cut, maybe in the middle
            // of a credential, whose rest nothing would know for one: its first line goes.
            let whole = if log.len() < read {
                &log[..]
            } else {
                match log.iter().position(|&b| b == b'\n') {
                    Some(end) => &log[end + 1..],
                    None => return "(the log ends in a line too long to be shown)".into(),
                }
            };
            brief::excerpt(whole, limit)
        }
        Ok(_) => "(GitHub has no log for this job)".into(),
        Err(e) => {
            report.errors.push(e.to_string());
            "(the log could not be read)".into()
        }
    }
}

/// The line a tag belongs to and the release its series comes after.
fn line_of<'f>(files: &'f ForkFiles, tag: &str) -> Option<(&'f str, &'f Released)> {
    let main = files.main.first()?;
    let key = files.config.series_key(tag).ok()?;
    if files.config.series_key(&main.tag).ok()? == key {
        Some((&files.config.lines.main, main))
    } else {
        Some((&files.config.lines.next, files.next.first().unwrap_or(main)))
    }
}

/// The line of a job and its brief.
#[allow(clippy::too_many_arguments)]
fn compose(
    settings: &Settings,
    repo: &Repo,
    pending: &Pending,
    failure: Option<&Failure>,
    github: &dyn GitHub,
    marker: &mut Marker,
    report: &mut Report,
) -> Result<(Option<String>, String)> {
    let name = &repo.github.full_name;
    let limit = settings.service.log_bytes;
    let log = match failure {
        Some(f) => log_of(github, name, f, limit, report),
        None => "(the run succeeded; no log was read)".into(),
    };
    let run = &pending.run;
    if pending.class == Class::OwnCi {
        let fixed = brief::OwnCi {
            repo: name,
            workflow: run.workflow_path(),
            run: run.id,
            branch: run.head_branch.as_deref(),
            commit: &run.head_sha,
            instead: failure.and_then(|f| f.instead),
        }
        .text();
        let named = |n: Option<&String>| n.map_or("unknown".into(), |n| one_line(n, 200));
        let data = format!(
            "workflow: {}\njob: {}\nstep: {}\n\n{log}",
            one_line(run.workflow_name(), 200),
            named(failure.and_then(|f| f.job_name.as_ref())),
            named(failure.and_then(|f| f.step.as_ref())),
        );
        return Ok((None, brief::with_data(&fixed, &data, marker)?));
    }
    let (Some(files), Some(registered)) = (repo.files.as_ref(), repo.entry) else {
        return Err(Error::Other(format!(
            "{name}: an upstream job without the fork's files"
        )));
    };
    let tag = pending.tag.as_deref();
    let line = tag.and_then(|t| line_of(files, t));
    // The line may not be there yet: a first release on `next` starts from `main`.
    let mut heads: Vec<&str> = line.iter().map(|(l, _)| *l).collect();
    heads.push(&files.config.lines.main);
    heads.dedup();
    let mut agents = None;
    'found: for head in heads {
        for file in [config::AGENTS_OVERRIDE, config::AGENTS] {
            match github::file(github, name, file, head) {
                Ok(Some(_)) => {
                    agents = Some(file);
                    break 'found;
                }
                Ok(None) => {}
                Err(e) => {
                    report.errors.push(e.to_string());
                    break 'found;
                }
            }
        }
    }
    let step = match failure {
        Some(f) => match f.instead {
            Some(how) => format!(
                "{} (no job had the conclusion failure; the one read ended as {how})",
                f.stage.name()
            ),
            None => f.stage.name().into(),
        },
        None => "nothing: the run succeeded".into(),
    };
    let fixed = brief::Upstream {
        repo: name,
        tag,
        agents,
        previous: line.map(|(_, r)| r.release.as_str()),
        patches: line.and_then(|(_, r)| r.patches),
        line: line.map(|(l, _)| l),
        step: &step,
        owned: Some(files.config.owned.patterns()),
        build: &registered.build,
        test: &registered.test,
        coverage_min: (registered.coverage == Coverage::Measured)
            .then_some(registered.coverage_min),
    }
    .text();
    Ok((
        line.map(|(l, _)| l.to_string()),
        brief::with_data(&fixed, &log, marker)?,
    ))
}

/// Record that `report`, with the briefs in it, has been written out. Until then its jobs stay
/// pending, and a later pass of the same database briefs them again.
pub fn settle(store: &mut Store, report: &Report, now: i64) -> Result<()> {
    store.briefed(&report.briefed, &utc(now))
}

/// One pass. `now` is the time in seconds since 1970.
pub fn pass(
    settings: &Settings,
    github: &dyn GitHub,
    store: &mut Store,
    now: i64,
    marker: &mut Marker,
) -> Result<Report> {
    let now = utc(now);
    let since = settings::timestamp(&settings.service.since);
    // A watermark ahead of the clock passes over every run, and says nothing.
    if since.as_ref().is_some_and(|since| *since > now) {
        return Err(Error::Config(
            "watch.toml: service.since is in the future".into(),
        ));
    }
    let first_start = store.first_start(&now)?;
    let watermark = since.unwrap_or(first_start);
    let mut report = Report {
        dry_run: true,
        watermark: watermark.clone(),
        ..Report::default()
    };
    if settings.service.since.is_empty() {
        report.notes.push(
            "service.since is empty: the watermark is this database's first start, and nothing \
             older is acted on"
                .into(),
        );
    }
    let mut repos = list(settings, github, store, &mut report)?;
    let mut pending = Vec::new();
    for (index, repo) in repos.iter_mut().enumerate() {
        match judge(index, repo, github, store, &watermark, &now, &mut report) {
            Ok(mut made) => pending.append(&mut made),
            // One repository that cannot be read does not stop the others.
            Err(e @ Error::Remote(_)) => report
                .errors
                .push(format!("{}: {e}", repo.github.full_name)),
            // A state that cannot be read or written is no repository's fault: a report
            // that lacks what is stored would be wrong.
            Err(e) => return Err(e),
        }
    }
    // The oldest first, as a queue.
    pending.sort_by(|a, b| (&a.run.created_at, a.run.id).cmp(&(&b.run.created_at, b.run.id)));
    let mut caps = Caps {
        jobs: 0,
        launches: 0,
        busy: BTreeSet::new(),
    };
    let most = settings.service.max_briefs as usize;
    report.left_out = pending.len().saturating_sub(most);
    if report.left_out > 0 {
        report.notes.push(format!(
            "{} jobs were left without a brief: one pass reads the logs for service.max_briefs = \
             {most} jobs, the oldest first; the others stay pending",
            report.left_out
        ));
    }
    for job in pending.iter().take(most) {
        let repo = &repos[job.repo];
        let name = &repo.github.full_name;
        // A brief that lacks what could not be read is shown, and written again later.
        let mut unread = report.errors.len();
        let failure = if job.class == Class::UpstreamClean {
            None
        } else {
            Some(match github::jobs(github, name, job.run.id) {
                Ok((jobs, cut)) => {
                    if cut {
                        report.errors.push(format!(
                            "the jobs of run {} of {name} are cut: there are more",
                            job.run.id
                        ));
                        // All that will ever be had of it: its brief is not written again.
                        unread += 1;
                    }
                    classify::failure(&jobs)
                }
                Err(e) => {
                    report.errors.push(e.to_string());
                    // Not read is not the same as no step ran.
                    Failure {
                        job: None,
                        job_name: None,
                        step: None,
                        stage: Stage::Unknown,
                        instead: None,
                    }
                }
            })
        };
        let stage = failure.as_ref().map(|f| f.stage);
        let own_ci = repo
            .entry
            .and_then(|e| e.own_ci)
            .unwrap_or(settings.agent.own_ci);
        let (need, what) = next(job.class, stage, job.tag.as_deref(), own_ci);
        let waits = match need {
            Need::Nothing => None,
            need => caps.take(settings, repo.github.id, need),
        };
        let (line, brief) = compose(
            settings,
            repo,
            job,
            failure.as_ref(),
            github,
            marker,
            &mut report,
        )?;
        if report.errors.len() == unread {
            report.briefed.push(job.job);
        }
        report.jobs.push(JobLine {
            job: job.job,
            key: job.key.clone(),
            class: job.class,
            repository: name.clone(),
            run: job.run.id,
            tag: job.tag.clone(),
            line,
            failed: stage,
            starts: need != Need::Nothing && waits.is_none(),
            waits,
            next: what.into(),
            brief,
        });
    }
    if report.jobs.iter().any(|j| j.class != Class::OwnCi) {
        report.notes.push(
            "no fork has passed `watch doctor` (not built yet): the service would act on none \
             until one has"
                .into(),
        );
    }
    // They quote GitHub and fork files, and the JSON report gives them as they are.
    for said in report.notes.iter_mut().chain(&mut report.errors) {
        *said = one_line(said, 500);
    }
    report.requests = github.requests();
    Ok(report)
}
