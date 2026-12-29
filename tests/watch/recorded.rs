//! GitHub as recorded: `data/routes.json` says which file answers which path. Answers are in
//! GitHub's shapes, written by hand; every name in them is made up.

use arf_forks::error::Result;
use arf_forks::watch::github::{Answer, GitHub, Request};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

/// What stands for a GitHub token in the recorded files, and is as long as one, so that no place
/// in a recorded log moves.
pub const STAND_IN: &str = "@a-github-token-is-made-as-the-test-runs";

/// A token as GitHub shapes them, made here: nothing shaped like a credential is stored.
pub fn token() -> String {
    format!("ghp_{}", "0123456789abcdefghijABCDEFGHIJ012345")
}

/// Where the recorded files are stored.
pub fn stored() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/watch/data")
}

fn with_token(bytes: &[u8]) -> Vec<u8> {
    let (stand_in, token) = (STAND_IN.as_bytes(), token().into_bytes());
    assert_eq!(stand_in.len(), token.len());
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at..].starts_with(stand_in) {
            out.extend_from_slice(&token);
            at += stand_in.len();
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    out
}

/// The recorded files as the tests read them: a copy made once for this run, in which the
/// stand-in is a token. Both the in-process answers and the `gh` of the command's tests read it.
pub fn data() -> PathBuf {
    static PREPARED: OnceLock<PathBuf> = OnceLock::new();
    PREPARED
        .get_or_init(|| {
            let prepared = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("watch-data");
            std::fs::create_dir_all(&prepared).unwrap();
            for entry in std::fs::read_dir(stored()).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name();
                let bytes = with_token(&std::fs::read(entry.path()).unwrap());
                // whole or not at all: another test program may be reading the same folder
                let part = prepared.join(format!(
                    ".{}.{}",
                    std::process::id(),
                    name.to_string_lossy()
                ));
                std::fs::write(&part, bytes).unwrap();
                std::fs::rename(&part, prepared.join(&name)).unwrap();
            }
            prepared
        })
        .clone()
}

pub struct Recorded {
    routes: BTreeMap<String, String>,
    /// Answers made by a test, before those of the files.
    bodies: BTreeMap<String, Vec<u8>>,
    /// Every path asked for, in order.
    pub asked: RefCell<Vec<String>>,
}

/// A path without the time it asks from: the recorded answer is the same for every time.
fn without_since(path: &str) -> String {
    match path.split_once("&created=") {
        Some((before, rest)) => {
            let after = rest.find('&').map_or("", |i| &rest[i..]);
            format!("{before}{after}")
        }
        None => path.to_string(),
    }
}

impl Recorded {
    pub fn new() -> Self {
        let text = std::fs::read(data().join("routes.json")).unwrap();
        Recorded {
            routes: serde_json::from_slice(&text).unwrap(),
            bodies: BTreeMap::new(),
            asked: RefCell::default(),
        }
    }

    /// Answer `path` with these bytes.
    pub fn body(mut self, path: &str, bytes: impl Into<Vec<u8>>) -> Self {
        self.bodies.insert(path.into(), bytes.into());
        self
    }

    /// Answer `path` with another file, or with nothing.
    pub fn route(mut self, path: &str, file: Option<&str>) -> Self {
        match file {
            Some(file) => self.routes.insert(path.into(), file.into()),
            None => self.routes.remove(path),
        };
        self
    }
}

impl GitHub for Recorded {
    fn get(&self, request: &Request) -> Result<Answer> {
        let path = request.path()?;
        self.asked.borrow_mut().push(path.clone());
        let key = without_since(&path);
        let found = match self.bodies.get(&key) {
            Some(bytes) => Some(bytes.clone()),
            None => self
                .routes
                .get(&key)
                .map(|file| std::fs::read(data().join(file)).unwrap()),
        };
        Ok(match found {
            Some(mut bytes) => {
                if let Some(tail) = request.tail() {
                    bytes.drain(..bytes.len().saturating_sub(tail));
                }
                Answer::Found(bytes)
            }
            None => Answer::Absent,
        })
    }

    fn requests(&self) -> u64 {
        self.asked.borrow().len() as u64
    }
}
