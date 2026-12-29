//! Build a release candidate: `candidate` for a fork that has releases, `adopt` for the first.

use crate::compose::{agents_name, compose, Composition};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::model::{Fork, Release, Releases, Shipped, State, UPSTREAM_REFS};
use crate::note;
use crate::replay::{compare_series, foreign_committer, recommit, replay};
use crate::report::Report;

pub const CANDIDATES: &str = "refs/arf/candidates/";

#[derive(Debug, Default, Clone)]
pub struct Request {
    pub tag: String,
    /// A series head handed in, instead of replaying the previous series.
    pub series: Option<String>,
    pub line: Option<String>,
    /// Unix seconds.
    pub date: i64,
    pub note: Option<String>,
    /// `adopt` only.
    pub build: Option<u64>,
    pub config_from: Option<String>,
    /// Re-create a series that has a foreign committer, instead of refusing it.
    pub recommit: bool,
}

pub fn candidate(fork: &Fork, request: &Request, report: &mut Report) -> Result<()> {
    check_request(request, report)?;
    let first = fork.bootstrap(request.config_from.as_deref())?;
    let releases = fork.releases(&first)?;
    let state = State::read(fork, &first, &releases)?;

    let line = match &request.line {
        Some(line) => known_line(&first, line)?,
        None => computed_line(fork, &first, &state, &releases, &request.tag)?,
    };
    report.line = Some(line.clone());
    // Naming `next` does not bring back what it has gone past. Naming `main` does: that is how
    // it enters a newer series, however far `next` is.
    if line == first.lines.next && state.passed_over(&first, &releases, &request.tag)? {
        return Err(passed_over(&request.tag, &line));
    }

    let basis = basis(fork, &first, &state, &line)?;
    report.head = Some(basis.head.clone());
    let Basis {
        head,
        config,
        releases,
        shipped,
        source,
        label,
    } = basis;
    let tag_commit = upstream_commit(fork, &config, &request.tag)?;
    report.upstream = Some(tag_commit.clone());
    let head_release = shipped.of(&label)?;
    let source = source.unwrap_or_else(|| head_release.clone());

    let previous = {
        let release = &source;
        let base = series_base(fork, &config, release)?;
        let series = format!("{}^2", release.commit);
        let series = fork.git.commit_id(&series)?.ok_or_else(|| {
            Error::Verify(vec![format!(
                "parents: {} is not a release commit",
                release.name
            )])
        })?;
        fork.series(&base, &series)?
    };
    report.previous = Some(source.name.clone());

    let (series_head, commits) = match &request.series {
        Some(rev) => {
            let (series_head, commits) =
                handed_in(fork, &config, rev, &tag_commit, request.recommit, report)?;
            report.commits = compare_series(&fork.git, &previous, &commits)?;
            (series_head, commits)
        }
        None => {
            let replayed = replay(&fork.git, &config.identity, &previous, &tag_commit)?;
            let commits = replayed.commits.iter().map(|c| c.new.clone()).collect();
            report.commits = replayed.commits;
            report.dropped = replayed.dropped;
            (replayed.head, commits)
        }
    };

    let unchanged = report.dropped.is_empty()
        && report.commits.len() == previous.len()
        && report.commits.iter().all(|c| !c.changed);
    let note = request.note.clone().unwrap_or_else(|| {
        let note = if unchanged {
            "carried unchanged"
        } else {
            "replayed"
        };
        note.to_string()
    });

    let head_base = upstream_commit(fork, &config, &head_release.tag)?;
    finish(
        fork,
        &config,
        report,
        Parts {
            tag_commit,
            series_head,
            commits,
            head,
            head_base: Some(head_base),
            line,
            build: fork.next_build(&config, &releases, &request.tag),
            note: Some(note),
        },
        request,
    )
}

pub fn adopt(fork: &Fork, request: &Request, report: &mut Report) -> Result<()> {
    check_request(request, report)?;
    let (Some(line), Some(series)) = (&request.line, &request.series) else {
        return Err(Error::Usage("adopt needs --line and --series".into()));
    };
    report.line = Some(line.clone());
    let head = fork
        .head(line)?
        .ok_or_else(|| Error::Config(format!("line {line} does not exist")))?
        .commit;
    report.head = Some(head.clone());
    let config = fork.config_at(&head)?;
    known_line(&config, line)?;
    if fork.line_head(&config, line)?.is_none() {
        return Err(Error::Config(format!(
            "line {line} is not on {}: candidate makes it from the main line",
            fork.remote
        )));
    }
    let releases = fork.releases(&config)?;
    let (_, shipped) = fork.shipped_on(&head, &releases)?;
    if let Shipped::Release(release) = &shipped {
        return Err(Error::Usage(format!(
            "line {line} already has release {}: use candidate",
            release.name
        )));
    }
    let tag_commit = upstream_commit(fork, &config, &request.tag)?;
    report.upstream = Some(tag_commit.clone());
    let (series_head, commits) =
        handed_in(fork, &config, series, &tag_commit, request.recommit, report)?;
    report.commits = compare_series(&fork.git, &[], &commits)?;

    let build = build_of_adopt(&releases, request)?
        .unwrap_or_else(|| fork.next_build(&config, &releases, &request.tag));
    finish(
        fork,
        &config,
        report,
        Parts {
            tag_commit,
            series_head,
            commits,
            head,
            head_base: agents_base(fork, &config, &shipped)?,
            line: line.clone(),
            build,
            note: request.note.clone(),
        },
        request,
    )
}

struct Parts {
    tag_commit: String,
    series_head: String,
    commits: Vec<String>,
    head: String,
    head_base: Option<String>,
    line: String,
    build: u64,
    note: Option<String>,
}

fn finish(
    fork: &Fork,
    config: &Config,
    report: &mut Report,
    parts: Parts,
    request: &Request,
) -> Result<()> {
    report.series = Some(parts.series_head.clone());
    let upstream = fork.git.tree(&parts.tag_commit)?;
    agents_name(&upstream)?;
    if let Some((commit, paths)) =
        fork.owned_in_series(config, &parts.tag_commit, &parts.commits)?
    {
        return Err(Error::OwnedInSeries { commit, paths });
    }
    let release = format!("{}-arf-{}", request.tag, parts.build);
    report.build = Some(parts.build);
    let (commit, tree) = compose(
        fork,
        config,
        &Composition {
            tag: &request.tag,
            tag_commit: &parts.tag_commit,
            series_head: &parts.series_head,
            patches: parts.commits.len(),
            head: &parts.head,
            head_base: parts.head_base.as_deref(),
            line: &parts.line,
            build: parts.build,
            date: request.date,
            note: parts.note.as_deref(),
            previous: report.previous.as_deref(),
        },
    )?;
    fork.git
        .bytes(&["update-ref", &format!("{CANDIDATES}{release}"), &commit])?;
    report.release = Some(release);
    report.commit = Some(commit);
    report.tree = Some(tree);
    Ok(())
}

fn check_request(request: &Request, report: &mut Report) -> Result<()> {
    report.tag = request.tag.clone();
    report.date = request.date;
    if request.date < 0 {
        return Err(Error::Usage("--date must not be negative".into()));
    }
    if request.recommit && request.series.is_none() {
        return Err(Error::Usage("--recommit needs --series".into()));
    }
    if let Some(note) = &request.note {
        note::check(note)?;
    }
    Ok(())
}

fn build_of_adopt(releases: &Releases, request: &Request) -> Result<Option<u64>> {
    if let Some(build) = request.build {
        let name = format!("{}-arf-{build}", request.tag);
        if build == 0 || releases.by_name.contains_key(&name) {
            return Err(Error::Usage(format!(
                "build {build} is zero or {name} exists"
            )));
        }
    }
    Ok(request.build)
}

/// The commit the series of a release sits on. That is its upstream tag's, unless upstream
/// has moved the tag since: then it is the commit the release's message records.
pub fn series_base(fork: &Fork, config: &Config, release: &Release) -> Result<String> {
    let current = upstream_commit(fork, config, &release.tag)?;
    let message = fork.git.commit(&release.commit)?.message;
    let start = format!("Upstream: {} (", release.tag);
    let recorded = String::from_utf8_lossy(&message).lines().find_map(|l| {
        l.strip_prefix(&start)?
            .strip_suffix(')')
            .map(str::to_string)
    });
    if let Some(recorded) = recorded.filter(|r| *r != current) {
        let series = format!("{}^2", release.commit);
        if fork.git.commit_id(&recorded)?.is_some() && fork.git.is_ancestor(&recorded, &series)? {
            return Ok(recorded);
        }
    }
    Ok(current)
}

fn known_line(config: &Config, line: &str) -> Result<String> {
    if line == config.lines.main || line == config.lines.next {
        return Ok(line.to_string());
    }
    Err(Error::Usage(format!(
        "no line {line}: the lines are {} and {}",
        config.lines.main, config.lines.next
    )))
}

fn passed_over(tag: &str, next: &str) -> Error {
    Error::Nothing(format!(
        "tag {tag} is older than what {next} has released: it is passed over"
    ))
}

fn computed_line(
    fork: &Fork,
    config: &Config,
    state: &State,
    releases: &Releases,
    tag: &str,
) -> Result<String> {
    let commit = upstream_commit(fork, config, tag)?;
    // A new build of a released tag stays on the line that release was made for.
    if let Some(release) = releases
        .by_name
        .values()
        .filter(|r| r.tag == tag)
        .max_by_key(|r| r.build)
    {
        let message = fork.git.commit(&release.commit)?.message;
        if let Some(line) = message_line(&message) {
            return known_line(config, &line);
        }
    }
    if state.main.release.is_none() {
        state.require_releases(fork, releases)?;
    }
    match state.line_of_new(fork, config, releases, tag, &commit)? {
        Some(line) => Ok(line.to_string()),
        None if state.passed_over(config, releases, tag)? => {
            Err(passed_over(tag, &config.lines.next))
        }
        None => Err(Error::Nothing(format!(
            "tag {tag} is not newer than what {} ships; give --line to build it anyway",
            config.lines.main
        ))),
    }
}

/// The `Line:` of a release commit's message.
pub fn message_line(message: &[u8]) -> Option<String> {
    String::from_utf8_lossy(message)
        .lines()
        .find_map(|l| l.strip_prefix("Line: "))
        .map(str::to_string)
}

/// The commit of an upstream tag that must be known and fit the pattern.
pub fn upstream_commit(fork: &Fork, config: &Config, tag: &str) -> Result<String> {
    if !config.is_upstream_tag(tag) {
        return Err(Error::Usage(format!(
            "{tag} does not match the fork's upstream tag pattern"
        )));
    }
    config.series_key(tag)?;
    fork.git
        .commit_id(&format!("{UPSTREAM_REFS}{tag}"))?
        .ok_or_else(|| Error::Usage(format!("no upstream tag {tag} here; run fetch-upstream")))
}

/// The upstream commit that says whose the agents file is in a head that ships `shipped`. A
/// lost release still records it in its message.
pub fn agents_base(fork: &Fork, config: &Config, shipped: &Shipped) -> Result<Option<String>> {
    let commit = match shipped {
        Shipped::Release(release) => return upstream_commit(fork, config, &release.tag).map(Some),
        Shipped::Lost(commit) => commit,
        Shipped::Nothing => return Ok(None),
    };
    let message = fork.git.commit(commit)?.message;
    let recorded = String::from_utf8_lossy(&message).lines().find_map(|l| {
        let (_, id) = l.strip_prefix("Upstream: ")?.rsplit_once(" (")?;
        id.strip_suffix(')').map(str::to_string)
    });
    match recorded {
        Some(id) => fork.git.commit_id(&id),
        None => Ok(None),
    }
}

/// What a release on a line is composed from, as things stand.
struct Basis {
    head: String,
    /// The configuration of that head: from here on it counts.
    config: Config,
    releases: Releases,
    shipped: Shipped,
    /// The release whose series is replayed; `None` where only `adopt` can go on.
    source: Option<Release>,
    /// The line whose release `shipped` is: main's for a `next` yet to be made.
    label: String,
}

fn basis(fork: &Fork, first: &Config, state: &State, line: &str) -> Result<Basis> {
    let is_next = line == first.lines.next;
    let own = if is_next { &state.next } else { &state.main };
    let head = match (&own.head, is_next, &state.main.head) {
        (Some(head), _, _) | (None, true, Some(head)) => head.commit.clone(),
        _ => return Err(Error::Config(format!("line {line} does not exist"))),
    };
    let config = fork.config_at(&head)?;
    let releases = fork.releases(&config)?;
    // A `next` that does not exist yet starts from main's head and main's release.
    let label = match &own.head {
        Some(_) => line.to_string(),
        None => first.lines.main.clone(),
    };
    let shipped = fork.shipped_on(&head, &releases)?.1;
    let source = match &shipped {
        Shipped::Release(release) => Some(match state.next_source() {
            Some(source) if is_next => source.clone(),
            _ => release.clone(),
        }),
        Shipped::Lost(_) | Shipped::Nothing => None,
    };
    Ok(Basis {
        head,
        config,
        releases,
        shipped,
        source,
        label,
    })
}

/// A line that had releases of its own and is not on the remote any more is gone, whatever a
/// local branch of that name still says.
fn is_gone(fork: &Fork, line: &str, first_parent: &str) -> Result<bool> {
    let tracked = format!("refs/remotes/{}/{line}", fork.remote);
    if fork.git.commit_id(&tracked)?.is_some() {
        return Ok(false);
    }
    let before = fork.git.commit(first_parent)?;
    Ok(before.parents.len() == 2 && message_line(&before.message).as_deref() == Some(line))
}

/// Stops a candidate whose line is gone, going by the candidate alone: for when there are no
/// settings to judge it by.
pub fn line_gone_of(fork: &Fork, commit: &str) -> Result<()> {
    let object = fork.git.commit(commit)?;
    if let (Some(line), [first_parent, _]) =
        (message_line(&object.message), object.parents.as_slice())
    {
        if is_gone(fork, &line, first_parent)? {
            return Err(Error::Remote(format!(
                "this candidate was composed against a state that has moved: the line moved \
                 since this candidate was composed: it was made on {first_parent}, {line} on {} \
                 is now gone",
                fork.remote
            )));
        }
    }
    Ok(())
}

/// Stops a candidate that was composed against another state than this one: its line's head
/// or the release whose series it replays is no longer what a new one would be composed from.
/// A commit that cannot be read for this is left to the invariants.
pub fn still_current(fork: &Fork, commit: &str, config_from: Option<&str>) -> Result<()> {
    let object = fork.git.commit(commit)?;
    let field = |name: &str| {
        String::from_utf8_lossy(&object.message)
            .lines()
            .find_map(|l| l.strip_prefix(name).map(str::to_string))
    };
    let (Some(line), Some(previous), [first_parent, _]) = (
        field("Line: "),
        field("Previous: "),
        object.parents.as_slice(),
    ) else {
        return Ok(());
    };
    let first = fork.bootstrap(config_from)?;
    if line != first.lines.main && line != first.lines.next {
        return Ok(());
    }
    let moved = |what: String| {
        Err(Error::Remote(format!(
            "this candidate was composed against a state that has moved: {what}"
        )))
    };
    let line_moved = |now: &str| {
        moved(format!(
            "the line moved since this candidate was composed: it was made on {first_parent}, \
             {line} on {} is now {now}",
            fork.remote
        ))
    };
    if is_gone(fork, &line, first_parent)? {
        return line_moved("gone");
    }
    let state = State::read(fork, &first, &fork.releases(&first)?)?;
    let basis = basis(fork, &first, &state, &line)?;
    if basis.head != *first_parent {
        return line_moved(&basis.head);
    }
    let now = basis.source.map_or_else(|| "none".to_string(), |r| r.name);
    if now != previous {
        return moved(format!(
            "it replays the series of {previous}, a new one on {line} would replay that of {now}"
        ));
    }
    Ok(())
}

/// The head and commits of a series that was handed in. Every committer has to be the fork:
/// a series that has another one is refused, or with `recreate` re-created.
fn handed_in(
    fork: &Fork,
    config: &Config,
    rev: &str,
    tag_commit: &str,
    recreate: bool,
    report: &mut Report,
) -> Result<(String, Vec<String>)> {
    let head = fork
        .git
        .commit_id(rev)?
        .ok_or_else(|| Error::Usage(format!("no commit {rev}")))?;
    let commits = fork.series(tag_commit, &head)?;
    let Some((commit, committer)) = foreign_committer(&fork.git, &config.identity, &commits)?
    else {
        return Ok((head, commits));
    };
    if !recreate {
        return Err(Error::ForeignCommitter { commit, committer });
    }
    report.recommitted = recommit(&fork.git, &config.identity, &commits, tag_commit)?;
    let commits: Vec<String> = report.recommitted.iter().map(|c| c.new.clone()).collect();
    let head = commits.last().cloned().unwrap_or(head);
    Ok((head, commits))
}
