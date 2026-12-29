//! GitHub through the `gh` command: `gh api` and GET, nothing else. `gh` holds the credential;
//! this program never sees it and never asks `gh` about it.

use crate::error::{Error, Result};
use crate::git::{seconds, NET_TIMEOUT};
use crate::watch::github::{Answer, GitHub, Request};
use crate::watch::text::one_line;
use std::cell::Cell;
use std::ffi::OsString;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The most bytes taken of an answer that is not a log.
const BODY_LIMIT: usize = 32 * 1024 * 1024;

/// Without it `gh` (2.108 does) refuses to print an answer that holds terminal escapes, as every
/// coloured log does. What is read is cleaned of them before anyone sees it.
const ESCAPES: &str = "--allow-escape-sequences";

/// The arguments of `gh` for a request. This is the only place they are made. A request has no
/// method and no field, so what comes out is a GET: `--method GET` is said outright, and no
/// option that would add a body (`-f`, `-F`, `--input`) is ever written.
pub fn arguments(request: &Request) -> Result<Vec<String>> {
    let mut args = vec![
        "api".into(),
        "--method".into(),
        "GET".into(),
        "--hostname".into(),
        "github.com".into(),
        "--header".into(),
        format!("Accept: {}", request.accept()),
    ];
    // The log and a file come as they are; JSON writes its control characters out.
    if matches!(request, Request::Log { .. } | Request::File { .. }) {
        args.push(ESCAPES.into());
    }
    args.push(request.path()?);
    Ok(args)
}

pub struct Gh {
    program: OsString,
    deadline: Duration,
    requests: Cell<u64>,
}

/// Everything a reader gives, of which only the last `limit` bytes are kept.
fn last(mut from: impl Read, limit: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut kept = Vec::new();
    let mut chunk = [0; 64 * 1024];
    let mut cut = false;
    loop {
        let read = from.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        kept.extend_from_slice(&chunk[..read]);
        // In big steps: moving the rest down at every read would be quadratic.
        if kept.len() > 2 * limit + chunk.len() {
            kept.drain(..kept.len() - limit);
            cut = true;
        }
    }
    if kept.len() > limit {
        kept.drain(..kept.len() - limit);
        cut = true;
    }
    Ok((kept, cut))
}

impl Gh {
    pub fn new() -> Result<Self> {
        Ok(Gh {
            program: "gh".into(),
            deadline: seconds(NET_TIMEOUT, 300)?,
            requests: Cell::new(0),
        })
    }
}

/// How a run of `gh` ended.
enum Ran {
    Answer(Answer),
    /// It does not know [`ESCAPES`]: it is older than the refusal that flag lifts.
    NoSuchFlag,
}

impl Gh {
    fn run(&self, request: &Request, args: &[String]) -> Result<Ran> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            // With these `gh` writes what it sends, the credential's header too, or colours
            // and reshapes the answer.
            .env_remove("GH_DEBUG")
            .env_remove("DEBUG")
            .env_remove("GH_FORCE_TTY")
            .env_remove("CLICOLOR_FORCE")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| Error::Remote(format!("cannot run gh: {e}")))?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let limit = request.tail().unwrap_or(BODY_LIMIT);
        let (send, done) = mpsc::channel();
        std::thread::spawn(move || {
            let errors = std::thread::spawn(move || stderr.map(|e| last(e, 4096)));
            let body = stdout.map(|o| last(o, limit));
            let _ = send.send((body, errors.join()));
        });
        let asked = request.path()?;
        let (body, errors) = match done.recv_timeout(self.deadline) {
            Ok(read) => read,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Remote(format!(
                    "gh did not answer {asked} within {} s",
                    self.deadline.as_secs()
                )));
            }
        };
        let status = child.wait()?;
        let (body, cut) = body.ok_or_else(|| Error::Remote("gh gave no output".into()))??;
        if status.success() {
            if cut && request.tail().is_none() {
                return Err(Error::Remote(format!("the answer to {asked} is too long")));
            }
            return Ok(Ran::Answer(Answer::Found(body)));
        }
        let message = errors
            .ok()
            .flatten()
            .and_then(|e| e.ok())
            .map(|(bytes, _)| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        if message.contains("(HTTP 404)") || message.contains("(HTTP 410)") {
            return Ok(Ran::Answer(Answer::Absent));
        }
        if message.contains(&format!("unknown flag: {ESCAPES}")) {
            return Ok(Ran::NoSuchFlag);
        }
        Err(Error::Remote(format!(
            "gh could not get {asked}: {}",
            one_line(message.trim(), 300)
        )))
    }
}

impl GitHub for Gh {
    fn get(&self, request: &Request) -> Result<Answer> {
        let mut args = arguments(request)?;
        self.requests.set(self.requests.get() + 1);
        if let Ran::Answer(answer) = self.run(request, &args)? {
            return Ok(answer);
        }
        // Refused before anything was asked of GitHub, so it is not counted twice.
        args.retain(|a| a != ESCAPES);
        match self.run(request, &args)? {
            Ran::Answer(answer) => Ok(answer),
            Ran::NoSuchFlag => Err(Error::Remote("gh refuses its arguments".into())),
        }
    }

    fn requests(&self) -> u64 {
        self.requests.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of each. The match below stops compiling when a request is added and not listed.
    fn every_request() -> Vec<Request> {
        let text = || "a/b".to_string();
        let all = vec![
            Request::Account { owner: "a".into() },
            Request::Viewer,
            Request::OrgRepositories {
                org: "a".into(),
                page: 1,
            },
            Request::UserRepositories {
                user: "a".into(),
                page: 1,
            },
            Request::ViewerRepositories { page: 1 },
            Request::Runs {
                repo: text(),
                since: "2026-12-01T00:00:00Z".into(),
                page: 1,
            },
            Request::Jobs {
                repo: text(),
                run: 1,
                page: 1,
            },
            Request::Log {
                repo: text(),
                job: 1,
                tail: 10,
            },
            Request::File {
                repo: text(),
                path: "-f".into(),
                reference: "--method=POST".into(),
            },
        ];
        for request in &all {
            match request {
                Request::Account { .. }
                | Request::Viewer
                | Request::OrgRepositories { .. }
                | Request::UserRepositories { .. }
                | Request::ViewerRepositories { .. }
                | Request::Runs { .. }
                | Request::Jobs { .. }
                | Request::Log { .. }
                | Request::File { .. } => {}
            }
        }
        all
    }

    #[test]
    fn every_request_is_a_get_and_no_other_can_be_built() {
        for request in every_request() {
            let args = arguments(&request).unwrap();
            assert_eq!(args[..3], ["api", "--method", "GET"], "{request:?}");
            assert_eq!(args[3..5], ["--hostname", "github.com"]);
            assert_eq!(args[5], "--header");
            assert!(args[6].starts_with("Accept: application/"));
            let raw = matches!(request, Request::Log { .. } | Request::File { .. });
            assert_eq!(args.len(), if raw { 9 } else { 8 }, "{request:?}");
            if raw {
                assert_eq!(args[7], ESCAPES);
            }
            let path = args.last().unwrap();
            assert!(
                path.starts_with("repos/") || path.starts_with("orgs/") || path.starts_with("user"),
                "{path}"
            );
            assert!(!path.contains(' '), "{path}");
        }
    }

    #[test]
    fn a_long_output_keeps_its_end() {
        let long: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let (kept, cut) = last(&long[..], 1000).unwrap();
        assert!(cut);
        assert_eq!(kept, long[long.len() - 1000..]);
        let (kept, cut) = last(&long[..10], 1000).unwrap();
        assert!(!cut);
        assert_eq!(kept, long[..10]);
    }
}
