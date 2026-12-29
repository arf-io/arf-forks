//! What the watcher asks GitHub. [`GitHub`] can only be asked a [`Request`], and every request
//! reads: there is no way to say what would change something.

use crate::error::{Error, Result};
use crate::watch::settings::is_full_name;
use crate::watch::text::one_line;
use serde::de::DeserializeOwned;
use serde::Deserialize;

/// The entries of one page, the most GitHub gives.
pub const PER_PAGE: usize = 100;
/// Pages taken of one list. GitHub itself gives no more than 1000 entries of a filtered list
/// of runs.
const PAGES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Account {
        owner: String,
    },
    /// Who the credential is.
    Viewer,
    OrgRepositories {
        org: String,
        page: usize,
    },
    UserRepositories {
        user: String,
        page: usize,
    },
    ViewerRepositories {
        page: usize,
    },
    /// The completed runs of a repository created at `since` or later.
    Runs {
        repo: String,
        since: String,
        page: usize,
    },
    Jobs {
        repo: String,
        run: u64,
        page: usize,
    },
    /// The last `tail` bytes of a job's log.
    Log {
        repo: String,
        job: u64,
        tail: usize,
    },
    File {
        repo: String,
        path: String,
        reference: String,
    },
}

/// Percent encoding of everything that is not unreserved; `/` stays where `slash` says so.
fn encode(text: &str, slash: bool) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (slash && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Request {
    /// The path and query below the API's root. Names that could change what is asked for are
    /// refused.
    pub fn path(&self) -> Result<String> {
        let account = |name: &str| {
            crate::watch::settings::is_name(name)
                .then(|| name.to_string())
                .ok_or_else(|| Error::Remote(format!("not an account name: {name:?}")))
        };
        let repo = |name: &str| {
            is_full_name(name)
                .then(|| name.to_string())
                .ok_or_else(|| Error::Remote(format!("not a repository name: {name:?}")))
        };
        let paged = |page: &usize| format!("per_page={PER_PAGE}&page={page}");
        Ok(match self {
            Request::Account { owner } => format!("users/{}", account(owner)?),
            Request::Viewer => "user".into(),
            Request::OrgRepositories { org, page } => {
                format!("orgs/{}/repos?type=all&{}", account(org)?, paged(page))
            }
            Request::UserRepositories { user, page } => {
                format!("users/{}/repos?type=owner&{}", account(user)?, paged(page))
            }
            Request::ViewerRepositories { page } => {
                format!("user/repos?affiliation=owner&{}", paged(page))
            }
            Request::Runs {
                repo: name,
                since,
                page,
            } => format!(
                "repos/{}/actions/runs?status=completed&created={}&{}",
                repo(name)?,
                encode(&format!(">={since}"), false),
                paged(page)
            ),
            Request::Jobs {
                repo: name,
                run,
                page,
            } => format!(
                "repos/{}/actions/runs/{run}/jobs?{}",
                repo(name)?,
                paged(page)
            ),
            Request::Log {
                repo: name, job, ..
            } => format!("repos/{}/actions/jobs/{job}/logs", repo(name)?),
            Request::File {
                repo: name,
                path,
                reference,
            } => {
                if path
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == "..")
                {
                    return Err(Error::Remote(format!("not a file path: {path:?}")));
                }
                format!(
                    "repos/{}/contents/{}?ref={}",
                    repo(name)?,
                    encode(path, true),
                    encode(reference, false)
                )
            }
        })
    }

    /// The media type asked for: a file comes as itself, everything else as JSON.
    pub fn accept(&self) -> &'static str {
        match self {
            Request::File { .. } => "application/vnd.github.raw+json",
            _ => "application/vnd.github+json",
        }
    }

    /// For a log, how many of the last bytes are wanted.
    pub fn tail(&self) -> Option<usize> {
        match self {
            Request::Log { tail, .. } => Some(*tail),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum Answer {
    Found(Vec<u8>),
    /// 404 or 410: there is no such thing, or no longer.
    Absent,
}

pub trait GitHub {
    fn get(&self, request: &Request) -> Result<Answer>;

    /// Requests made so far.
    fn requests(&self) -> u64;
}

#[derive(Debug, Clone, Deserialize)]
pub struct Account {
    pub login: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Repository {
    pub id: u64,
    pub full_name: String,
    pub default_branch: String,
    pub archived: bool,
    pub disabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RepositoryRef {
    pub id: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Run {
    pub id: u64,
    pub name: Option<String>,
    /// The workflow file, sometimes with `@ref` behind it.
    pub path: String,
    pub head_branch: Option<String>,
    pub head_sha: String,
    pub event: String,
    pub conclusion: Option<String>,
    pub workflow_id: u64,
    pub created_at: String,
    pub display_title: String,
    /// The repository the head commit is in; absent when it was deleted.
    pub head_repository: Option<RepositoryRef>,
}

impl Run {
    pub fn workflow_path(&self) -> &str {
        self.path.split('@').next().unwrap_or_default()
    }

    /// The workflow's name, or else its file.
    pub fn workflow_name(&self) -> &str {
        self.name.as_deref().unwrap_or(self.workflow_path())
    }
}

#[derive(Debug, Deserialize)]
struct RunPage {
    total_count: u64,
    /// Read one by one: one run that lacks something must not hide the others for good.
    workflow_runs: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Step {
    pub name: String,
    pub conclusion: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub conclusion: Option<String>,
    /// Absent when the job never started.
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
struct JobPage {
    jobs: Vec<Job>,
}

fn parsed<T: DeserializeOwned>(request: &Request, body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|e| {
        Error::Remote(format!(
            "GitHub's answer to {}: {}",
            request.path().unwrap_or_default(),
            one_line(&e.to_string(), 200)
        ))
    })
}

fn found<T: DeserializeOwned>(github: &dyn GitHub, request: &Request) -> Result<Option<T>> {
    match github.get(request)? {
        Answer::Found(body) => parsed(request, &body).map(Some),
        Answer::Absent => Ok(None),
    }
}

/// Every page of a list, and whether there was more than was taken.
fn pages<T>(mut page: impl FnMut(usize) -> Result<Vec<T>>) -> Result<(Vec<T>, bool)> {
    let mut all = Vec::new();
    for number in 1..=PAGES {
        let mut some = page(number)?;
        let full = some.len() >= PER_PAGE;
        all.append(&mut some);
        if !full {
            return Ok((all, false));
        }
    }
    Ok((all, true))
}

/// The repositories of an account or an organization.
pub fn repositories(github: &dyn GitHub, owner: &str) -> Result<(Vec<Repository>, bool)> {
    let account: Account = found(
        github,
        &Request::Account {
            owner: owner.into(),
        },
    )?
    .ok_or_else(|| Error::Remote(format!("GitHub knows no account {owner}")))?;
    // An organization's private repositories are only in its own list, a person's only in the
    // list of who is signed in.
    let own = account.kind != "Organization"
        && found::<Account>(github, &Request::Viewer)?
            .is_some_and(|v| v.login.eq_ignore_ascii_case(owner));
    pages(|page| {
        let request = if account.kind == "Organization" {
            Request::OrgRepositories {
                org: owner.into(),
                page,
            }
        } else if own {
            Request::ViewerRepositories { page }
        } else {
            Request::UserRepositories {
                user: owner.into(),
                page,
            }
        };
        found(github, &request)?
            .ok_or_else(|| Error::Remote(format!("GitHub lists no repositories of {owner}")))
    })
}

/// The runs of a repository as listed.
#[derive(Debug, Default)]
pub struct Runs {
    pub runs: Vec<Run>,
    /// Whether there were more than were taken.
    pub cut: bool,
    /// The runs of the list that could not be read, a line each.
    pub unread: Vec<String>,
}

/// The completed runs of a repository since `since`. A repository without Actions has none.
pub fn runs(github: &dyn GitHub, repo: &str, since: &str) -> Result<Runs> {
    let mut total = 0;
    let (listed, more) = pages(|page| {
        let request = Request::Runs {
            repo: repo.into(),
            since: since.into(),
            page,
        };
        Ok(match found::<RunPage>(github, &request)? {
            Some(p) => {
                total = p.total_count;
                p.workflow_runs
            }
            None => Vec::new(),
        })
    })?;
    let cut = more || total > listed.len() as u64;
    let mut all = Runs {
        cut,
        ..Runs::default()
    };
    for value in listed {
        let id = value.get("id").and_then(serde_json::Value::as_u64);
        match serde_json::from_value::<Run>(value) {
            Ok(run) => all.runs.push(run),
            Err(e) => all.unread.push(format!(
                "run {} cannot be read: {}",
                id.map_or("without an id".into(), |id| id.to_string()),
                one_line(&e.to_string(), 200)
            )),
        }
    }
    Ok(all)
}

/// The jobs of a run, and whether there were more than were taken.
pub fn jobs(github: &dyn GitHub, repo: &str, run: u64) -> Result<(Vec<Job>, bool)> {
    pages(|page| {
        let request = Request::Jobs {
            repo: repo.into(),
            run,
            page,
        };
        // Unlike a list of runs, this one is there for every run there is: without it
        // nothing is known of the run's steps.
        Ok(found::<JobPage>(github, &request)?
            .ok_or_else(|| {
                Error::Remote(format!(
                    "GitHub has no {}",
                    request.path().unwrap_or_default()
                ))
            })?
            .jobs)
    })
}

/// The end of a job's log, or `None` when GitHub has none any more.
pub fn log_tail(github: &dyn GitHub, repo: &str, job: u64, tail: usize) -> Result<Option<Vec<u8>>> {
    Ok(
        match github.get(&Request::Log {
            repo: repo.into(),
            job,
            tail,
        })? {
            Answer::Found(bytes) => Some(bytes),
            Answer::Absent => None,
        },
    )
}

/// One file of a repository at a ref, or `None` when it has no such file.
pub fn file(
    github: &dyn GitHub,
    repo: &str,
    path: &str,
    reference: &str,
) -> Result<Option<Vec<u8>>> {
    Ok(
        match github.get(&Request::File {
            repo: repo.into(),
            path: path.into(),
            reference: reference.into(),
        })? {
            Answer::Found(bytes) => Some(bytes),
            Answer::Absent => None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_would_ask_for_something_else_are_refused() {
        for repo in [
            "graphql", "a/b/c", "a/..", "-a/b", "a/b?x=1", "a b/c", "a/{repo}",
        ] {
            let request = Request::Jobs {
                repo: repo.into(),
                run: 1,
                page: 1,
            };
            assert!(request.path().is_err(), "{repo}");
        }
        for path in ["../secrets", "a//b", "/etc", "."] {
            let request = Request::File {
                repo: "a/b".into(),
                path: path.into(),
                reference: "main".into(),
            };
            assert!(request.path().is_err(), "{path}");
        }
    }

    #[test]
    fn what_comes_from_outside_is_encoded() {
        let request = Request::File {
            repo: "a/b".into(),
            path: "arf/fork.toml".into(),
            reference: "x&y#z".into(),
        };
        assert_eq!(
            request.path().unwrap(),
            "repos/a/b/contents/arf/fork.toml?ref=x%26y%23z"
        );
    }
}
