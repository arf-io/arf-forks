//! The command line.

use crate::error::{Error, Result};
use crate::git::{require_version, Git};
use crate::lock;
use crate::model::Fork;
use crate::release::{adopt, candidate, Request};
use crate::report::Report;
use crate::verify::{verify, Target};
use crate::watch::settings::{self, Settings};
use crate::watch::state::Store;
use crate::{plan, promote, publish, series, status, sync, upstream, watch};
use lexopt::prelude::*;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The variable that pins the upstream address, as `--upstream-url` does.
const PIN: &str = "ARF_FORKS_UPSTREAM_URL";

const USAGE: &str = "\
usage: arf-forks [-C DIR] [--remote NAME] [--config-from REF] [--no-sync]
                 [--upstream-url URL] COMMAND

  status [--json]
  fetch-upstream [--accept-moved T]...
  plan [--all] [--json]
  candidate --tag T [--series REF] [--line L] [--date SECONDS] [--note TEXT] [--recommit] [--report FILE]
  adopt --tag T --series REF --line L [--build N] [--date SECONDS] [--note TEXT] [--recommit] [--report FILE]
  publish --release T-arf-N [--expect COMMIT] [--dry-run]
  verify [--release NAME | --candidate NAME | --all]
  series --release NAME [--range-diff OTHER]
  watch --once --dry-run [--config FILE] [--dry-run-state DIR] [--json]
  promote --into LINE --head COMMIT --head-name BRANCH --expect-base COMMIT --push-to URL
          --identity \"Name <email>\" [--tag-scheme date] [--date YYYY-MM-DD] [--dry-run] [--json]

promote merges development into integration or integration into main, tags the merge and
pushes both; it needs no --remote and no settings of a fork.

exit codes: 0 done, 1 unexpected error, 2 usage or configuration, 3 replay or merge conflict,
4 nothing to do, 5 owned path collides with upstream, 6 verification failed or a merge that
was not checked, 7 the remote moved, the push was refused or (promote) its outcome is unknown

-h, --help       this text
-V, --version    the version and the commit it was built from
";

#[derive(Debug, Default)]
struct Options {
    command: Option<String>,
    dir: Option<PathBuf>,
    remote: Option<String>,
    config_from: Option<String>,
    json: bool,
    all: bool,
    dry_run: bool,
    recommit: bool,
    no_sync: bool,
    upstream_url: Option<String>,
    accept_moved: Vec<String>,
    tag: Option<String>,
    series: Option<String>,
    line: Option<String>,
    date: Option<i64>,
    /// `--date` as it was given; `promote` takes a day, the others take seconds.
    date_text: Option<String>,
    into: Option<String>,
    head: Option<String>,
    head_name: Option<String>,
    expect_base: Option<String>,
    push_to: Option<String>,
    identity: Option<String>,
    tag_scheme: Option<String>,
    note: Option<String>,
    report: Option<PathBuf>,
    build: Option<u64>,
    release: Option<String>,
    expect: Option<String>,
    candidate: Option<String>,
    range_diff: Option<String>,
    once: bool,
    config: Option<PathBuf>,
    dry_run_state: Option<PathBuf>,
    help: bool,
    version: bool,
}

/// The options each command takes, beside the ones every command takes.
fn allowed(command: &str) -> Option<&'static [&'static str]> {
    Some(match command {
        "status" => &["json"],
        "fetch-upstream" => &["accept-moved"],
        "plan" => &["all", "json"],
        "candidate" => &[
            "tag", "series", "line", "date", "note", "recommit", "report",
        ],
        "adopt" => &[
            "tag", "series", "line", "build", "date", "note", "recommit", "report",
        ],
        "publish" => &["release", "expect", "dry-run"],
        "verify" => &["release", "candidate", "all"],
        "series" => &["release", "range-diff"],
        "watch" => &["once", "dry-run", "config", "dry-run-state", "json"],
        "promote" => &[
            "into",
            "head",
            "head-name",
            "expect-base",
            "push-to",
            "identity",
            "tag-scheme",
            "date",
            "dry-run",
            "json",
        ],
        _ => return None,
    })
}

fn parse(args: Vec<OsString>) -> std::result::Result<Options, lexopt::Error> {
    let mut o = Options::default();
    let mut given = Vec::new();
    let mut parser = lexopt::Parser::from_args(args);
    while let Some(arg) = parser.next()? {
        if let Long(name) = arg {
            if !matches!(
                name,
                "remote" | "config-from" | "no-sync" | "upstream-url" | "help" | "version"
            ) {
                given.push(name.to_string());
            }
        }
        let text = |p: &mut lexopt::Parser| p.value()?.string();
        match arg {
            Short('C') => o.dir = Some(parser.value()?.into()),
            Short('h') | Long("help") => o.help = true,
            Short('V') | Long("version") => o.version = true,
            Long("remote") => o.remote = Some(text(&mut parser)?),
            Long("config-from") => o.config_from = Some(text(&mut parser)?),
            Long("json") => o.json = true,
            Long("no-sync") => o.no_sync = true,
            Long("upstream-url") => o.upstream_url = Some(text(&mut parser)?),
            Long("accept-moved") => o.accept_moved.push(text(&mut parser)?),
            Long("all") => o.all = true,
            Long("dry-run") => o.dry_run = true,
            Long("recommit") => o.recommit = true,
            Long("tag") => o.tag = Some(text(&mut parser)?),
            Long("series") => o.series = Some(text(&mut parser)?),
            Long("line") => o.line = Some(text(&mut parser)?),
            Long("date") => o.date_text = Some(text(&mut parser)?),
            Long("into") => o.into = Some(text(&mut parser)?),
            Long("head") => o.head = Some(text(&mut parser)?),
            Long("head-name") => o.head_name = Some(text(&mut parser)?),
            Long("expect-base") => o.expect_base = Some(text(&mut parser)?),
            Long("push-to") => o.push_to = Some(text(&mut parser)?),
            Long("identity") => o.identity = Some(text(&mut parser)?),
            Long("tag-scheme") => o.tag_scheme = Some(text(&mut parser)?),
            Long("note") => o.note = Some(text(&mut parser)?),
            Long("report") => o.report = Some(parser.value()?.into()),
            Long("build") => o.build = Some(parser.value()?.parse()?),
            Long("release") => o.release = Some(text(&mut parser)?),
            Long("expect") => o.expect = Some(text(&mut parser)?),
            Long("candidate") => o.candidate = Some(text(&mut parser)?),
            Long("range-diff") => o.range_diff = Some(text(&mut parser)?),
            Long("once") => o.once = true,
            Long("config") => o.config = Some(parser.value()?.into()),
            Long("dry-run-state") => o.dry_run_state = Some(parser.value()?.into()),
            Value(v) if o.command.is_none() => o.command = Some(v.string()?),
            other => return Err(other.unexpected()),
        }
    }
    if o.help || o.version {
        return Ok(o);
    }
    let command = o.command.clone().ok_or("no command")?;
    let options = allowed(&command).ok_or_else(|| format!("no command {command}"))?;
    if let Some(wrong) = given.iter().find(|g| !options.contains(&g.as_str())) {
        return Err(format!("{command} takes no --{wrong}").into());
    }
    if command != "promote" {
        if let Some(date) = &o.date_text {
            o.date = Some(
                date.parse::<i64>()
                    .map_err(|e| format!("--date {date}: {e}"))?,
            );
        }
    }
    Ok(o)
}

/// Run one command and return its exit code.
pub fn run(args: Vec<OsString>) -> u8 {
    match parse(args)
        .map_err(|e| Error::Usage(format!("{e}\n{USAGE}")))
        .and_then(dispatch)
    {
        Ok(()) => 0,
        Err(e) => {
            // Exit 4 is an answer, not a failure.
            if !(matches!(&e, Error::Nothing(m) if m.is_empty())) {
                eprintln!("arf-forks: {e}");
            }
            e.exit_code()
        }
    }
}

fn out(text: &str) -> Result<()> {
    let mut stdout = std::io::stdout();
    stdout.write_all(text.as_bytes())?;
    Ok(stdout.flush()?)
}

fn json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string_pretty(value)
        .map(|s| s + "\n")
        .map_err(|e| Error::Other(e.to_string()))
}

fn need(value: Option<String>, name: &str) -> Result<String> {
    value.ok_or_else(|| Error::Usage(format!("--{name} is needed")))
}

/// `watch`: exit 4 when there is nothing it would do, 7 when GitHub could not be read.
fn watch_once(o: &Options) -> Result<()> {
    if o.dir.is_some()
        || o.remote.is_some()
        || o.config_from.is_some()
        || o.upstream_url.is_some()
        || o.no_sync
    {
        return Err(Error::Usage(
            "watch takes no -C, --remote, --config-from, --upstream-url or --no-sync".into(),
        ));
    }
    if !o.dry_run {
        return Err(Error::Usage("only --dry-run exists yet".into()));
    }
    if !o.once {
        return Err(Error::Usage(
            "only --once --dry-run exists yet: give --once".into(),
        ));
    }
    let path = match &o.config {
        Some(path) => path.clone(),
        None => settings::default_path()?,
    };
    let settings = Settings::load(&path)?;
    let mut store = match &o.dry_run_state {
        Some(dir) => Store::in_folder(dir, &settings.state_dir())?,
        None => Store::in_memory()?,
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Other("the clock is before 1970".into()))?
        .as_secs() as i64;
    let report = watch::pass::pass(
        &settings,
        &watch::gh::Gh::new()?,
        &mut store,
        now,
        &mut watch::brief::random_marker,
    )?;
    out(&if o.json {
        json(&report)?
    } else {
        report.text()
    })?;
    watch::pass::settle(&mut store, &report, now)?;
    if !report.errors.is_empty() {
        Err(Error::Remote(format!(
            "{} things could not be read",
            report.errors.len()
        )))
    } else if report.jobs.is_empty() {
        Err(Error::Nothing(String::new()))
    } else {
        Ok(())
    }
}

fn dispatch(o: Options) -> Result<()> {
    if o.help {
        return out(USAGE);
    }
    if o.version {
        return out(concat!(
            "arf-forks ",
            env!("CARGO_PKG_VERSION"),
            " (",
            env!("ARF_FORKS_COMMIT"),
            ")\n"
        ));
    }
    // The service works on no repository of its own: none of what follows is for it.
    if o.command.as_deref() == Some("watch") {
        return watch_once(&o);
    }
    require_version()?;
    let fork = Fork {
        git: Git::open(o.dir.as_deref().unwrap_or_else(|| ".".as_ref()))?,
        remote: o.remote.clone().unwrap_or_else(|| "origin".into()),
    };
    lock::clear_stale(&fork.git)?;
    // Every command that can write refs holds the lock to its end. Without the sync that
    // leaves out those that only read.
    let reads_only = matches!(
        o.command.as_deref(),
        Some("status" | "plan" | "verify" | "series")
    );
    let _lock = if o.no_sync && reads_only {
        None
    } else {
        Some(lock::hold(&fork.git)?)
    };
    let from = o.config_from.as_deref();
    // One line for each tag that looks like a release and is none. A fork whose settings
    // cannot be read says so in the command itself.
    let warn = || -> Result<()> {
        let Ok(config) = fork.bootstrap(from) else {
            return Ok(());
        };
        for stray in fork.releases(&config)?.strays {
            eprintln!(
                "arf-forks: warning: stray tag {}: {}",
                stray.name, stray.reason
            );
        }
        Ok(())
    };
    // What the remote has now, before anything is read from it.
    let sync = || {
        if o.no_sync {
            Ok(())
        } else {
            sync::sync(&fork)
        }
    };
    match o.command.as_deref().unwrap_or_default() {
        "status" => {
            sync()?;
            let status = status::status(&fork, &fork.bootstrap(from)?)?;
            out(&if o.json {
                json(&status)?
            } else {
                status.text()
            })?;
            let refused = status.refused();
            if !refused.is_empty() {
                Err(Error::NotContinuation(refused.join("\n")))
            } else if status.tags.iter().any(|t| t.new) {
                Ok(())
            } else {
                Err(Error::Nothing(String::new()))
            }
        }
        "fetch-upstream" => {
            sync()?;
            // Set but empty is a pin too: it fails rather than pinning nothing.
            let pin = o
                .upstream_url
                .clone()
                .or_else(|| std::env::var_os(PIN).map(|v| v.to_string_lossy().into_owned()));
            let fetched = upstream::fetch_upstream(
                &fork,
                &fork.bootstrap(from)?,
                &o.accept_moved,
                pin.as_deref(),
            )?;
            for name in &fetched.skipped {
                eprintln!(
                    "arf-forks: warning: upstream tag {name} is named like a release; skipped"
                );
            }
            out(&format!(
                "{} new tags {}\n",
                fetched.new.len(),
                fetched.new.join(" ")
            ))?;
            if fetched.moved.is_empty() {
                Ok(())
            } else {
                Err(Error::TagMoved(fetched.moved.join("\n")))
            }
        }
        "plan" => {
            sync()?;
            warn()?;
            let plan::Plan { attempts, refused } =
                plan::plan(&fork, &fork.bootstrap(from)?, o.all)?;
            if o.json {
                // A workflow reads the array; an empty one is an answer like any other.
                out(&json(&attempts)?)?;
            } else {
                for a in &attempts {
                    out(&format!(
                        "{} on {}: {} from {}\n",
                        a.tag, a.line, a.release, a.previous
                    ))?;
                }
            }
            if !refused.is_empty() {
                Err(Error::NotContinuation(refused.join("\n")))
            } else if attempts.is_empty() && !o.json {
                Err(Error::Nothing("no new tag".into()))
            } else {
                Ok(())
            }
        }
        command @ ("candidate" | "adopt") => {
            let date = match o.date {
                Some(date) => date,
                None => SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| Error::Other("the clock is before 1970".into()))?
                    .as_secs() as i64,
            };
            let request = Request {
                tag: need(o.tag.clone(), "tag")?,
                series: o.series.clone(),
                line: o.line.clone(),
                date,
                note: o.note.clone(),
                build: o.build,
                config_from: o.config_from.clone(),
                recommit: o.recommit,
            };
            let mut report = Report {
                tag: request.tag.clone(),
                ..Report::default()
            };
            let result = sync().and_then(|()| {
                warn()?;
                if command == "adopt" {
                    adopt(&fork, &request, &mut report)
                } else {
                    candidate(&fork, &request, &mut report)
                }
            });
            if let Err(e) = &result {
                report.fail(e);
            }
            if let Some(path) = &o.report {
                std::fs::write(path, json(&report)?)
                    .map_err(|e| Error::Other(format!("cannot write {}: {e}", path.display())))?;
            }
            out(&report.text())?;
            result
        }
        "publish" => {
            let name = need(o.release.clone(), "release")?;
            sync()?;
            let done = publish::publish(&fork, &name, o.expect.as_deref(), o.dry_run, from)?;
            for note in &done.notes {
                eprintln!("arf-forks: {note}");
            }
            let tag = done
                .upstream_tag
                .as_ref()
                .map_or(String::new(), |t| format!(" (with upstream tag {t})"));
            out(&format!(
                "{} {} on {} of {}: {}{tag}\n",
                if done.pushed {
                    "published"
                } else {
                    "would publish"
                },
                done.release,
                done.line,
                fork.remote,
                done.commit
            ))
        }
        "verify" => {
            let target = match (o.release.clone(), o.candidate.clone(), o.all) {
                (Some(name), None, false) => Target::Release(name),
                (None, Some(name), false) => Target::Candidate(name),
                (None, None, _) => Target::All,
                _ => {
                    return Err(Error::Usage(
                        "give one of --release, --candidate and --all".into(),
                    ))
                }
            };
            sync()?;
            let checked = verify(&fork, &target, from)?;
            out(&format!("verified: {}\n", checked.join(" ")))
        }
        "series" => {
            let name = need(o.release.clone(), "release")?;
            sync()?;
            let config = fork.bootstrap(from)?;
            out(&series::series(
                &fork,
                &config,
                &name,
                o.range_diff.as_deref(),
            )?)
        }
        "promote" => {
            // No `sync`: what is promoted is read from the address that it is pushed to.
            let request = promote::Request {
                into: need(o.into.clone(), "into")?,
                head: need(o.head.clone(), "head")?,
                head_name: need(o.head_name.clone(), "head-name")?,
                expect_base: need(o.expect_base.clone(), "expect-base")?,
                push_to: need(o.push_to.clone(), "push-to")?,
                identity: need(o.identity.clone(), "identity")?,
                tag_scheme: o.tag_scheme.clone(),
                date: o.date_text.clone(),
                dry_run: o.dry_run,
            };
            let done = promote::promote(&fork.git, &request)?;
            out(&if o.json { json(&done)? } else { done.text() })
        }
        _ => Err(Error::Usage(USAGE.into())),
    }
}
