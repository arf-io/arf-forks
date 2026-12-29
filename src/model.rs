//! Upstream tags, lines and releases of a fork, as the repository has them.

use crate::config::{self, parse_release, Config};
use crate::error::{Error, Result};
use crate::git::Git;
use crate::version;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Upstream's tags, by their names; only `fetch-upstream` writes here.
pub const UPSTREAM_REFS: &str = "refs/arf/upstream/";
/// The release tags of the fork's remote, by their names.
pub const RELEASE_REFS: &str = "refs/arf/releases/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub name: String,
    /// The upstream tag it is built on.
    pub tag: String,
    pub build: u64,
    pub commit: String,
}

impl Release {
    fn newer(&self, other: &Release) -> bool {
        version::compare(&self.tag, &other.tag).then(self.build.cmp(&other.build))
            == Ordering::Greater
    }
}

/// The head of a line and the ref it was read from.
#[derive(Debug, Clone)]
pub struct Head {
    pub from: String,
    pub commit: String,
}

pub struct Fork {
    pub git: Git,
    pub remote: String,
}

impl Fork {
    /// The head of a branch: the remote-tracking one when there is one, else the local one.
    pub fn head(&self, branch: &str) -> Result<Option<Head>> {
        for from in [
            format!("refs/remotes/{}/{branch}", self.remote),
            format!("refs/heads/{branch}"),
        ] {
            if let Some(commit) = self.git.commit_id(&from)? {
                return Ok(Some(Head { from, commit }));
            }
        }
        Ok(None)
    }

    pub fn has_remote(&self) -> Result<bool> {
        let out = self
            .git
            .run(&["remote", "get-url", "--", &self.remote], &[], None)?;
        Ok(out.status.success())
    }

    /// The head of a configured line. While there is a remote, only the main line may still be
    /// a local branch, as before a fork's first release: a local branch of another line says
    /// nothing about what the remote has.
    pub fn line_head(&self, config: &Config, line: &str) -> Result<Option<Head>> {
        let head = self.head(line)?;
        if line == config.lines.main || !self.has_remote()? {
            return Ok(head);
        }
        let tracked = format!("refs/remotes/{}/", self.remote);
        Ok(head.filter(|h| h.from.starts_with(&tracked)))
    }

    /// The configuration as a commit has it.
    pub fn config_at(&self, rev: &str) -> Result<Config> {
        match self.git.file(rev, config::PATH)? {
            Some(text) => Config::parse(&text),
            None => Err(Error::Config(format!("{rev} has no {}", config::PATH))),
        }
    }

    /// The configuration to start from, before the names of the lines are known: from `from`
    /// when given, else from the remote's `main`. Only a repository without the remote has
    /// nothing better than its own `main` and `HEAD`.
    pub fn bootstrap(&self, from: Option<&str>) -> Result<Config> {
        if let Some(rev) = from {
            return self.config_at(rev);
        }
        let tracked = format!("refs/remotes/{}/main", self.remote);
        let candidates = if self.has_remote()? {
            vec![tracked]
        } else {
            let head = self.head("main")?.map(|h| h.from);
            head.into_iter().chain(["HEAD".to_string()]).collect()
        };
        for rev in &candidates {
            if self.git.commit_id(rev)?.is_some() && self.git.file(rev, config::PATH)?.is_some() {
                return self.config_at(rev);
            }
        }
        Err(Error::Config(format!(
            "no {} in {}; give --config-from REF",
            config::PATH,
            candidates.join(" or ")
        )))
    }

    /// Refuse a shallow repository when the cut is in history that is read: what is missing
    /// there would make releases into strays without a word.
    fn require_history(&self, config: &Config) -> Result<()> {
        let mut tips = Vec::new();
        for line in [&config.lines.main, &config.lines.next] {
            tips.extend(self.head(line)?.map(|h| h.commit));
        }
        for refs in [RELEASE_REFS, UPSTREAM_REFS, "refs/arf/candidates/"] {
            tips.push(format!("--glob={refs}"));
        }
        match self.git.shallow_cut(&tips)? {
            Some(commit) => Err(Error::Usage(format!(
                "this repository is shallow and history that releases are read from ends at \
                 {commit}; git fetch --unshallow"
            ))),
            None => Ok(()),
        }
    }

    /// The releases of the fork, and the strays. A tag `<T>-arf-<N>` of the fork's remote is a
    /// release if and only if
    ///
    /// 1. its commit is on the first-parent chain of the remote head of a configured line,
    /// 2. that commit has exactly two parents,
    /// 3. upstream's tag `T` is here and is an ancestor of the second parent, and
    /// 4. the commit records the tag's name, in its subject `Release <name>`.
    ///
    /// Every other tag of that form is a stray and counts for nothing.
    pub fn releases(&self, config: &Config) -> Result<Releases> {
        self.require_history(config)?;
        let mut on_a_line = HashSet::new();
        for line in [&config.lines.main, &config.lines.next] {
            let tracked = format!("refs/remotes/{}/{line}", self.remote);
            if let Some(head) = self.git.commit_id(&tracked)? {
                on_a_line.extend(self.git.lines(&["rev-list", "--first-parent", &head])?);
            }
        }
        let commits = self.tag_commits(RELEASE_REFS, |name| parse_release(name).is_some())?;
        let mut releases = Releases::default();
        for from in self
            .git
            .lines(&["for-each-ref", "--format=%(refname)", RELEASE_REFS])?
        {
            let Some(name) = from.strip_prefix(RELEASE_REFS) else {
                continue;
            };
            let Some((tag, build)) = parse_release(name) else {
                continue;
            };
            let Some(commit) = commits.get(name) else {
                releases.stray(name, "does not name a commit".into());
                continue;
            };
            let why = if on_a_line.contains(commit) {
                self.why_no_release(name, tag, commit)?
            } else {
                Some("not on the first-parent chain of a line".into())
            };
            if let Some(why) = why {
                releases.stray(name, why);
                continue;
            }
            let release = Release {
                tag: tag.to_string(),
                build,
                commit: commit.clone(),
                name: name.to_string(),
            };
            releases
                .by_commit
                .entry(commit.clone())
                .or_default()
                .push(release.clone());
            releases.by_name.insert(name.to_string(), release);
        }
        Ok(releases)
    }

    /// Rules 2 to 4 of a release, for a commit of a line tagged `name`.
    fn why_no_release(&self, name: &str, tag: &str, commit: &str) -> Result<Option<String>> {
        let object = self.git.commit(commit)?;
        let [_, series] = object.parents.as_slice() else {
            return Ok(Some("its commit does not have two parents".into()));
        };
        let Some(upstream) = self.git.commit_id(&format!("{UPSTREAM_REFS}{tag}"))? else {
            return Ok(Some(format!(
                "release of an unknown upstream tag: there is no {UPSTREAM_REFS}{tag}"
            )));
        };
        if !self.git.is_ancestor(&upstream, series)? {
            return Ok(Some(format!(
                "upstream tag {tag} is not in the history of its second parent"
            )));
        }
        Ok(match object.subject().strip_prefix("Release ") {
            Some(recorded) if recorded == name => None,
            Some(recorded) => Some(format!("its commit records the release {recorded}")),
            None => Some("its commit records no release name".into()),
        })
    }

    /// The upstream tags known here, oldest first, each with its commit.
    pub fn upstream_tags(&self, config: &Config) -> Result<Vec<(String, String)>> {
        let mut tags: Vec<_> = self
            .tag_commits(UPSTREAM_REFS, |name| config.is_upstream_tag(name))?
            .into_iter()
            .collect();
        tags.sort_by(|a, b| version::compare(&a.0, &b.0).then_with(|| a.0.cmp(&b.0)));
        for (name, _) in &tags {
            config.series_key(name)?;
        }
        Ok(tags)
    }

    /// Names under `prefix` that pass `wanted`, with the commits they lead to.
    fn tag_commits(
        &self,
        prefix: &str,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<String, String>> {
        let names: Vec<String> = self
            .git
            .lines(&["for-each-ref", "--format=%(refname)", prefix])?
            .iter()
            .filter_map(|r| r.strip_prefix(prefix))
            .filter(|name| wanted(name))
            .map(str::to_string)
            .collect();
        let mut out = BTreeMap::new();
        if names.is_empty() {
            return Ok(out);
        }
        let ids = self.batch_ids(
            &names
                .iter()
                .map(|n| format!("{prefix}{n}^{{commit}}"))
                .collect::<Vec<_>>(),
        )?;
        for (name, id) in names.into_iter().zip(ids) {
            // A tag of a tree or a file is no release of anybody.
            if let Some(id) = id {
                out.insert(name, id);
            }
        }
        Ok(out)
    }

    /// The object id each revision names, in one call of git.
    pub fn batch_ids(&self, revs: &[String]) -> Result<Vec<Option<String>>> {
        let mut input = revs.join("\n");
        input.push('\n');
        let out = self.git.run(
            &["cat-file", "--batch-check=%(objectname)"],
            &[],
            Some(input.as_bytes()),
        )?;
        if !out.status.success() {
            return Err(Error::Other("git cat-file --batch-check failed".into()));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|line| (!line.contains(' ')).then(|| line.to_string()))
            .collect())
    }

    /// What the line that starts at `head` ships, and the commits above it. A commit that was
    /// made as a release and that no release names ends the search: an older release would
    /// stand in for one that was lost.
    pub fn shipped_on(&self, head: &str, releases: &Releases) -> Result<(Vec<String>, Shipped)> {
        let mut above = Vec::new();
        for line in self.git.lines(&[
            "log",
            "--first-parent",
            "--format=%H%x00%P%x00%s",
            "--end-of-options",
            head,
        ])? {
            let mut fields = line.splitn(3, '\0');
            let (Some(id), Some(parents), Some(subject)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err(Error::Other(format!("git log printed {line:?}")));
            };
            if let Some(release) = releases.newest_at(id) {
                return Ok((above, Shipped::Release(release.clone())));
            }
            let made_as_release = parents.split(' ').count() == 2
                && subject
                    .strip_prefix("Release ")
                    .is_some_and(|name| parse_release(name).is_some());
            if made_as_release {
                return Ok((above, Shipped::Lost(id.to_string())));
            }
            above.push(id.to_string());
        }
        Ok((above, Shipped::Nothing))
    }

    /// The commits of a series, oldest first: `series` must be `base` plus a linear run of
    /// non-merge commits.
    pub fn series(&self, base: &str, series: &str) -> Result<Vec<String>> {
        let mut parents = HashMap::new();
        for line in self.git.lines(&[
            "rev-list",
            "--parents",
            "--end-of-options",
            &format!("{base}..{series}"),
        ])? {
            let mut ids = line.split(' ').map(str::to_string);
            if let Some(id) = ids.next() {
                parents.insert(id, ids.collect::<Vec<_>>());
            }
        }
        let mut commits = Vec::new();
        let mut at = series.to_string();
        while at != base {
            match parents.get(&at).map(Vec::as_slice) {
                Some([parent]) => {
                    commits.push(at);
                    at = parent.clone();
                }
                Some([]) | None => {
                    return Err(Error::NotLinear(format!(
                        "series {series} is not on top of {base}"
                    )))
                }
                Some(_) => {
                    return Err(Error::NotLinear(format!("series has a merge commit: {at}")))
                }
            }
        }
        commits.reverse();
        Ok(commits)
    }

    /// The first series commit that changes a file of the fork, with those files. Both names
    /// of the agents file count as such, whichever is in use on this tag.
    pub fn owned_in_series(
        &self,
        config: &Config,
        base: &str,
        commits: &[String],
    ) -> Result<Option<(String, Vec<String>)>> {
        let mut parent = base;
        for commit in commits {
            let paths: Vec<String> = self
                .git
                .changed_paths(parent, commit)?
                .iter()
                .filter(|p| {
                    config.owned.matches(p)
                        || p.as_slice() == config::AGENTS.as_bytes()
                        || p.as_slice() == config::AGENTS_OVERRIDE.as_bytes()
                })
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect();
            if !paths.is_empty() {
                return Ok(Some((commit.clone(), paths)));
            }
            parent = commit;
        }
        Ok(None)
    }

    /// The build number of the next release of `tag`.
    pub fn next_build(&self, config: &Config, releases: &Releases, tag: &str) -> u64 {
        let highest = releases
            .by_name
            .values()
            .filter(|r| r.tag == tag)
            .map(|r| r.build)
            .max()
            .unwrap_or(0);
        (highest + 1).max(config.first_build.get(tag).copied().unwrap_or(1))
    }
}

/// A tag of the fork's remote that has the form of a release and is none.
#[derive(Debug, Clone, Serialize)]
pub struct Stray {
    pub name: String,
    pub reason: String,
}

#[derive(Default)]
pub struct Releases {
    pub by_name: BTreeMap<String, Release>,
    pub strays: Vec<Stray>,
    by_commit: HashMap<String, Vec<Release>>,
}

impl Releases {
    fn stray(&mut self, name: &str, reason: String) {
        self.strays.push(Stray {
            name: name.to_string(),
            reason,
        });
    }

    pub fn stray_named(&self, name: &str) -> Option<&Stray> {
        self.strays.iter().find(|s| s.name == name)
    }

    /// The release of that name, or why there is none.
    pub fn get(&self, name: &str) -> Result<&Release> {
        self.by_name.get(name).ok_or_else(|| {
            Error::Usage(match self.stray_named(name) {
                Some(stray) => format!("{name} is a stray tag: {}", stray.reason),
                None => format!("no release {name}"),
            })
        })
    }

    pub fn newest_at(&self, commit: &str) -> Option<&Release> {
        self.by_commit
            .get(commit)?
            .iter()
            .reduce(|a, b| if b.newer(a) { b } else { a })
    }
}

/// What a line ships.
pub enum Shipped {
    Release(Release),
    /// The commit of a release that nothing names any more.
    Lost(String),
    Nothing,
}

impl Shipped {
    /// The release, or the error that no release can be composed on a guess.
    pub fn of(self, line: &str) -> Result<Release> {
        let why = match self {
            Shipped::Release(release) => return Ok(release),
            Shipped::Lost(commit) => format!(
                ": the release commit {commit} on it is named by no release (status lists the \
                 stray tags)"
            ),
            Shipped::Nothing => String::new(),
        };
        Err(Error::NoRelease(format!(
            "line {line} has no release yet{why}; the first release of a line is made with adopt"
        )))
    }
}

/// What stands on the two lines.
pub struct LineState {
    pub name: String,
    pub head: Option<Head>,
    pub release: Option<Release>,
}

pub struct State {
    pub main: LineState,
    pub next: LineState,
    /// The newest upstream tag released anywhere in the history of `next`.
    next_newest: Option<String>,
}

impl State {
    pub fn read(fork: &Fork, config: &Config, releases: &Releases) -> Result<Self> {
        let line = |name: &str| -> Result<LineState> {
            let head = fork.line_head(config, name)?;
            let release = match &head {
                Some(h) => match fork.shipped_on(&h.commit, releases)?.1 {
                    Shipped::Release(release) => Some(release),
                    Shipped::Lost(_) | Shipped::Nothing => None,
                },
                None => None,
            };
            Ok(LineState {
                name: name.to_string(),
                head,
                release,
            })
        };
        let next = line(&config.lines.next)?;
        // The whole history, not the head alone: a new build of an older release takes
        // nothing back.
        let mut next_newest: Option<&str> = None;
        if let Some(head) = &next.head {
            let chain = fork
                .git
                .lines(&["rev-list", "--first-parent", &head.commit])?;
            let chain: HashSet<&str> = chain.iter().map(String::as_str).collect();
            next_newest = releases
                .by_name
                .values()
                .filter(|r| chain.contains(r.commit.as_str()))
                .map(|r| r.tag.as_str())
                .max_by(|a, b| version::compare(a, b));
        }
        Ok(State {
            main: line(&config.lines.main)?,
            next_newest: next_newest.map(str::to_string),
            next,
        })
    }

    /// Whether `next` has gone past a tag that would have been its own: newer than what `main`
    /// ships, of another series and never released, but not newer than what `next` released.
    pub fn passed_over(&self, config: &Config, releases: &Releases, tag: &str) -> Result<bool> {
        let (Some(shipped), Some(newest)) = (&self.main.release, &self.next_newest) else {
            return Ok(false);
        };
        Ok(version::compare(tag, &shipped.tag) == Ordering::Greater
            && version::compare(tag, newest) != Ordering::Greater
            && !releases.by_name.values().any(|r| r.tag == tag)
            && config.series_key(tag)? != config.series_key(&shipped.tag)?)
    }

    /// Stops unless every line that exists has a release of its own to go on from.
    pub fn require_releases(&self, fork: &Fork, releases: &Releases) -> Result<()> {
        for line in [&self.main, &self.next] {
            if line.release.is_some() {
                continue;
            }
            let shipped = match &line.head {
                Some(head) => fork.shipped_on(&head.commit, releases)?.1,
                // `next` may be made later, from main.
                None if line.name == self.next.name => continue,
                None => Shipped::Nothing,
            };
            shipped.of(&line.name)?;
        }
        Ok(())
    }

    /// The release whose series `next` carries forward: its own newest one, unless `main`
    /// has a newer version.
    pub fn next_source(&self) -> Option<&Release> {
        match (&self.next.release, &self.main.release) {
            (Some(next), Some(main))
                if version::compare(&main.tag, &next.tag) == Ordering::Greater =>
            {
                Some(main)
            }
            (Some(next), _) => Some(next),
            (None, main) => main.as_ref(),
        }
    }

    /// The configuration that counts for a release on `line`, as for `candidate`: that of
    /// the line's own head, or of main's for a line yet to be made.
    pub fn config_of(&self, fork: &Fork, line: &str) -> Result<Config> {
        let own = if line == self.next.name {
            &self.next
        } else {
            &self.main
        };
        let head = own.head.as_ref().or(self.main.head.as_ref());
        let head = head.ok_or_else(|| Error::Config(format!("line {line} does not exist")))?;
        fork.config_at(&head.commit)
    }

    /// The line a new upstream tag belongs to, or `None` when the tag is not new: it has a
    /// release, it is not newer than what `main` ships, or `next` has passed it over. A tag of the series `main` ships
    /// is `main`'s and has to descend from the shipped one; every other one is `next`'s.
    pub fn line_of_new(
        &self,
        fork: &Fork,
        config: &Config,
        releases: &Releases,
        tag: &str,
        commit: &str,
    ) -> Result<Option<&str>> {
        let Some(shipped) = &self.main.release else {
            return Ok(None);
        };
        if version::compare(tag, &shipped.tag) != Ordering::Greater
            || releases.by_name.values().any(|r| r.tag == tag)
        {
            return Ok(None);
        }
        if config.series_key(tag)? != config.series_key(&shipped.tag)? {
            let passed = self.passed_over(config, releases, tag)?;
            return Ok((!passed).then_some(self.next.name.as_str()));
        }
        let base = format!("{UPSTREAM_REFS}{}", shipped.tag);
        let base = fork.git.commit_id(&base)?.ok_or_else(|| {
            Error::Other(format!(
                "upstream tag {} of release {} is missing; run fetch-upstream",
                shipped.tag, shipped.name
            ))
        })?;
        if !fork.git.is_ancestor(&base, commit)? {
            return Err(Error::NotContinuation(format!(
                "not-a-continuation: tag {tag} ({commit}) is of the series that {} ships, but \
                 does not descend from {} ({base})",
                self.main.name, shipped.tag
            )));
        }
        Ok(Some(&self.main.name))
    }
}
