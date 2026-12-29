//! The `git` program. Arguments are always passed one by one, never through a shell.

use crate::error::{Error, Result};
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// The longest a transfer may take, in seconds.
pub(crate) const NET_TIMEOUT: &str = "ARF_FORKS_NET_TIMEOUT";
const NET_TIMEOUT_DEFAULT: u64 = 300;

/// Variables that would configure or redirect a transfer, or ask a person something.
const TRANSFER: [&str; 8] = [
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_ALLOW_PROTOCOL",
    "GIT_PROTOCOL_FROM_USER",
    "GIT_SSL_NO_VERIFY",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
];

/// Variables that would point git at another repository than the one asked for.
const REDIRECTS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// Merge settings that decide what a replay makes, at the values it is made with.
const MERGE_SETTINGS: [&str; 5] = [
    "merge.renames=true",
    "merge.directoryRenames=conflict",
    "merge.conflictStyle=merge",
    "merge.renameLimit=7000",
    "diff.renameLimit=7000",
];

pub struct Git {
    dir: PathBuf,
    /// A git folder of this program's own over the repository's objects, removed with this.
    private: Option<PathBuf>,
}

impl Drop for Git {
    fn drop(&mut self) {
        if let Some(dir) = &self.private {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// The parts of a commit object that a replay keeps, as raw bytes.
pub struct CommitObject {
    pub tree: String,
    pub parents: Vec<String>,
    pub author_name: Vec<u8>,
    pub author_email: Vec<u8>,
    /// Seconds and time zone, as git stores them: `1700000000 +0100`.
    pub author_date: String,
    pub committer_name: Vec<u8>,
    pub committer_email: Vec<u8>,
    pub committer_time: i64,
    pub encoding: Option<String>,
    pub message: Vec<u8>,
}

impl CommitObject {
    pub fn subject(&self) -> String {
        let first: Vec<&[u8]> = self
            .message
            .split(|&b| b == b'\n')
            .take_while(|line| !line.is_empty())
            .collect();
        String::from_utf8_lossy(&first.join(&b' ')).into_owned()
    }

    fn parse(id: &str, raw: &[u8]) -> Result<Self> {
        let bad = || Error::Other(format!("cannot read commit object {id}"));
        let end = raw.windows(2).position(|w| w == b"\n\n").ok_or_else(bad)?;
        let mut commit = CommitObject {
            tree: String::new(),
            parents: Vec::new(),
            author_name: Vec::new(),
            author_email: Vec::new(),
            author_date: String::new(),
            committer_name: Vec::new(),
            committer_email: Vec::new(),
            committer_time: 0,
            encoding: None,
            message: raw[end + 2..].to_vec(),
        };
        for line in raw[..end].split(|&b| b == b'\n') {
            // `Name <email> seconds zone`: name, e-mail and date.
            let person = |v: &[u8]| {
                let open = v.iter().position(|&b| b == b'<').ok_or_else(bad)?;
                let close = v.iter().rposition(|&b| b == b'>').ok_or_else(bad)?;
                if close < open {
                    return Err(bad());
                }
                Ok((
                    v[..open].trim_ascii_end().to_vec(),
                    v[open + 1..close].to_vec(),
                    String::from_utf8_lossy(&v[close + 1..]).trim().to_string(),
                ))
            };
            if let Some(v) = line.strip_prefix(b"tree ") {
                commit.tree = String::from_utf8_lossy(v).into_owned();
            } else if let Some(v) = line.strip_prefix(b"parent ") {
                commit.parents.push(String::from_utf8_lossy(v).into_owned());
            } else if let Some(v) = line.strip_prefix(b"encoding ") {
                commit.encoding = Some(String::from_utf8_lossy(v).into_owned());
            } else if let Some(v) = line.strip_prefix(b"author ") {
                (commit.author_name, commit.author_email, commit.author_date) = person(v)?;
            } else if let Some(v) = line.strip_prefix(b"committer ") {
                let (name, email, date) = person(v)?;
                commit.committer_name = name;
                commit.committer_email = email;
                commit.committer_time = date
                    .split(' ')
                    .next()
                    .and_then(|w| w.parse().ok())
                    .ok_or_else(bad)?;
            }
        }
        Ok(commit)
    }
}

/// A file of a tree: its mode and object id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub mode: String,
    pub id: String,
}

/// No prompt and no askpass program: git fails where it would have waited for a person.
fn unattended(command: &mut Command) {
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        // Set and empty, it stands before `core.askPass` and `SSH_ASKPASS`.
        .env("GIT_ASKPASS", "")
        .env_remove("SSH_ASKPASS")
        .env("SSH_ASKPASS_REQUIRE", "never");
}

/// A number of seconds from the environment.
pub fn seconds(name: &str, default: u64) -> Result<Duration> {
    let value = match std::env::var_os(name) {
        None => Some(default),
        Some(v) => v.to_str().and_then(|v| v.parse().ok()),
    };
    value
        .map(Duration::from_secs)
        .ok_or_else(|| Error::Usage(format!("{name} must be a number of seconds")))
}

fn overdue<S: AsRef<OsStr>>(args: &[S], deadline: Duration) -> String {
    let what = args
        .iter()
        .map(|a| a.as_ref().to_string_lossy())
        .find(|a| ["ls-remote", "fetch", "push"].contains(&a.as_ref()));
    format!(
        "git {} did not end within the deadline of {} s ({NET_TIMEOUT}) and was stopped",
        what.as_deref().unwrap_or("transfer"),
        deadline.as_secs()
    )
}

/// Kill a process and all that descends from it. What git starts, `ssh` or a remote helper,
/// could otherwise finish a push that was reported as failed. A process group would do it too,
/// but would keep an interrupt at the terminal from reaching the transfer.
fn stop_tree(root: u32) {
    let signal = |signal: &str, pid: u32| {
        let _ = Command::new("kill")
            .args([signal, &pid.to_string()])
            .stderr(Stdio::null())
            .status();
    };
    // Each is stopped before its children are looked for, so that it starts no further one.
    let mut found = vec![root];
    let mut next = 0;
    while next < found.len() {
        signal("-STOP", found[next]);
        found.extend(children(found[next]));
        next += 1;
    }
    for pid in found {
        signal("-KILL", pid);
    }
}

fn children(of: u32) -> Vec<u32> {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    processes
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            // The parent is the second field after the name, which is in parentheses.
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .and_then(|(_, rest)| rest.split_whitespace().nth(1))
                    .is_some_and(|parent| parent.parse() == Ok(of))
            })
        })
        .collect()
}

/// An index file of our own, removed when it goes out of scope.
pub struct TempIndex(PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Git {
    pub fn open(dir: &Path) -> Result<Self> {
        let git = Git {
            dir: dir.to_path_buf(),
            private: None,
        };
        let out = git.run(&["rev-parse", "--git-common-dir"], &[], None)?;
        if !out.status.success() {
            return Err(Error::Usage(format!(
                "{} is not a git repository",
                dir.display()
            )));
        }
        Ok(git)
    }

    fn command<S: AsRef<OsStr>>(&self, args: &[S]) -> Command {
        let mut command = Command::new("git");
        for name in REDIRECTS {
            command.env_remove(name);
        }
        command.env("GIT_NO_REPLACE_OBJECTS", "1");
        match &self.private {
            None => {
                command.arg("-C").arg(&self.dir);
            }
            Some(private) => {
                for name in TRANSFER {
                    command.env_remove(name);
                }
                command
                    .env_remove("GIT_ATTR_SOURCE")
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_ATTR_NOSYSTEM", "1")
                    // The repository's objects, and nothing else of it.
                    .env("GIT_OBJECT_DIRECTORY", &self.dir)
                    .arg("--git-dir")
                    .arg(private)
                    .args(["-c", "core.attributesFile=/dev/null"]);
                for setting in MERGE_SETTINGS {
                    command.args(["-c", setting]);
                }
            }
        }
        unattended(&mut command);
        command.args(args);
        command
    }

    /// Run git and hand back whatever it did; the caller judges the status.
    pub fn run<S: AsRef<OsStr>>(
        &self,
        args: &[S],
        env: &[(&str, &OsStr)],
        input: Option<&[u8]>,
    ) -> Result<Output> {
        let mut command = self.command(args);
        for (name, value) in env {
            command.env(name, value);
        }
        // Without a deadline there is always an answer.
        Self::finish(command, input, None)?.ok_or_else(|| Error::Other("git gave no answer".into()))
    }

    /// Talk to the fork's remote, for no longer than the deadline.
    pub fn reach<S: AsRef<OsStr>>(&self, args: &[S], input: Option<&[u8]>) -> Result<Output> {
        let deadline = seconds(NET_TIMEOUT, NET_TIMEOUT_DEFAULT)?;
        Self::finish(self.command(args), input, Some(deadline))?
            .ok_or_else(|| Error::Remote(overdue(args, deadline)))
    }

    /// Fetch or list from an address the fork's settings name: without the person's and the
    /// system's configuration, without asking anything, and over https alone (and, for the
    /// tests, `file`). The repository's own configuration still applies, and so does the
    /// deadline.
    pub fn transfer(&self, file: bool, args: &[&str], input: Option<&[u8]>) -> Result<Output> {
        let mut all = vec![
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
        ];
        if file {
            all.extend(["-c", "protocol.file.allow=always"]);
        }
        all.extend(args);
        let mut command = self.command(&all);
        for name in TRANSFER {
            command.env_remove(name);
        }
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        unattended(&mut command);
        let deadline = seconds(NET_TIMEOUT, NET_TIMEOUT_DEFAULT)?;
        Self::finish(command, input, Some(deadline))?
            .ok_or_else(|| Error::UpstreamDeadline(overdue(args, deadline)))
    }

    /// What git wrote and how it ended, or `None` when the deadline passed: then it is stopped,
    /// with everything it started.
    fn finish(
        mut command: Command,
        input: Option<&[u8]>,
        deadline: Option<Duration>,
    ) -> Result<Option<Output>> {
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| Error::Other(format!("cannot run git: {e}")))?;
        // Feed stdin from a thread: git may fill its output pipe before it has read it all.
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
            let input = input.to_vec();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&input);
            });
        }
        let Some(deadline) = deadline else {
            return Ok(Some(child.wait_with_output()?));
        };
        let pid = child.id();
        let (send, done) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(child.wait_with_output());
        });
        match done.recv_timeout(deadline) {
            Ok(out) => Ok(Some(out?)),
            Err(_) => {
                stop_tree(pid);
                // It is dead; this only collects it.
                let _ = done.recv_timeout(Duration::from_secs(5));
                Ok(None)
            }
        }
    }

    fn checked<S: AsRef<OsStr>>(
        &self,
        args: &[S],
        env: &[(&str, &OsStr)],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let out = self.run(args, env, input)?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        let words: Vec<_> = args
            .iter()
            .map(|a| a.as_ref().to_string_lossy().into_owned())
            .collect();
        Err(Error::Other(format!(
            "git {} failed: {}",
            words.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }

    pub fn bytes<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<Vec<u8>> {
        self.checked(args, &[], None)
    }

    /// Output without its trailing newline.
    pub fn text<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<String> {
        Ok(trimmed(self.bytes(args)?))
    }

    pub fn lines<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<Vec<String>> {
        Ok(self.text(args)?.lines().map(str::to_string).collect())
    }

    /// The commit a revision names, or `None` when it names nothing.
    pub fn commit_id(&self, rev: &str) -> Result<Option<String>> {
        let spec = format!("{rev}^{{commit}}");
        let out = self.run(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &spec,
            ],
            &[],
            None,
        )?;
        Ok(out.status.success().then(|| trimmed(out.stdout)))
    }

    pub fn tree_id(&self, rev: &str) -> Result<String> {
        self.text(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{tree}}"),
        ])
    }

    pub fn is_ancestor(&self, older: &str, newer: &str) -> Result<bool> {
        let out = self.run(&["merge-base", "--is-ancestor", older, newer], &[], None)?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(Error::Other(format!(
                "git merge-base failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))),
        }
    }

    /// The first commit reachable from `tips` at which a shallow repository cuts its history.
    pub fn shallow_cut(&self, tips: &[String]) -> Result<Option<String>> {
        let path = self.common_dir()?.join("shallow");
        let cut = match std::fs::read_to_string(&path) {
            Ok(text) if !text.trim().is_empty() => text,
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::Other(format!("cannot read {}: {e}", path.display()))),
        };
        let cut: std::collections::HashSet<&str> = cut.lines().collect();
        let mut args = vec!["rev-list", "--ignore-missing"];
        args.extend(tips.iter().map(String::as_str));
        Ok(self
            .lines(&args)?
            .into_iter()
            .find(|commit| cut.contains(commit.as_str())))
    }

    pub fn commit(&self, id: &str) -> Result<CommitObject> {
        CommitObject::parse(id, &self.bytes(&["cat-file", "commit", id])?)
    }

    /// The bytes of a file at a revision, or `None` when it is not there.
    pub fn file(&self, rev: &str, path: &str) -> Result<Option<Vec<u8>>> {
        let spec = format!("{rev}:{path}");
        let out = self.run(&["cat-file", "blob", &spec], &[], None)?;
        Ok(out.status.success().then_some(out.stdout))
    }

    /// Every file of a tree, by path.
    pub fn tree(&self, rev: &str) -> Result<std::collections::BTreeMap<Vec<u8>, Entry>> {
        let raw = self.bytes(&["ls-tree", "-r", "-z", "--full-tree", rev])?;
        let mut files = std::collections::BTreeMap::new();
        for record in raw.split(|&b| b == 0).filter(|r| !r.is_empty()) {
            let tab = record
                .iter()
                .position(|&b| b == b'\t')
                .ok_or_else(|| Error::Other("cannot read git ls-tree".into()))?;
            let head = String::from_utf8_lossy(&record[..tab]);
            let mut words = head.split(' ');
            let mode = words.next().unwrap_or_default().to_string();
            let id = words.nth(1).unwrap_or_default().to_string();
            files.insert(record[tab + 1..].to_vec(), Entry { mode, id });
        }
        Ok(files)
    }

    /// The paths that differ between two trees.
    pub fn changed_paths(&self, from: &str, to: &str) -> Result<Vec<Vec<u8>>> {
        let raw = self.bytes(&[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-only",
            "--end-of-options",
            from,
            to,
        ])?;
        Ok(raw
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    }

    pub fn write_blob(&self, content: &[u8]) -> Result<String> {
        Ok(trimmed(self.checked(
            &["hash-object", "-w", "--stdin", "--no-filters"],
            &[],
            Some(content),
        )?))
    }

    pub fn temp_index(&self) -> Result<TempIndex> {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let mut path = self.common_dir()?;
        path.push(format!(
            "arf-index.{}.{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        Ok(TempIndex(path))
    }

    /// The git folder that all work trees of the repository share.
    pub fn common_dir(&self) -> Result<PathBuf> {
        let out = self.bytes(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let out = out.strip_suffix(b"\n").unwrap_or(&out);
        Ok(PathBuf::from(OsStr::from_bytes(out)))
    }

    /// The same objects under a git folder that has no configuration, attributes, refs or work
    /// tree but its own, without the person's and the system's: what a command makes here
    /// depends on what it is given alone.
    pub fn private(&self) -> Result<Git> {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = |args: &[&str]| -> Result<PathBuf> {
            let out = self.bytes(args)?;
            let out = out.strip_suffix(b"\n").unwrap_or(&out);
            Ok(PathBuf::from(OsStr::from_bytes(out)))
        };
        let absolute = ["rev-parse", "--path-format=absolute"];
        let objects = path(&[absolute[0], absolute[1], "--git-path", "objects"])?;
        let mut dir = path(&[absolute[0], absolute[1], "--git-common-dir"])?;
        dir.push(format!(
            "arf-replay.{}.{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let format = self.text(&["rev-parse", "--show-object-format"])?;
        let init = Git {
            dir: self.dir.clone(),
            private: None,
        };
        let mut args: Vec<std::ffi::OsString> = [
            "init",
            "-q",
            "--bare",
            "--template=",
            &format!("--object-format={format}"),
        ]
        .map(Into::into)
        .to_vec();
        args.push(dir.clone().into());
        init.bytes(&args)?;
        Ok(Git {
            dir: objects,
            private: Some(dir),
        })
    }

    /// Compose a tree: that of `base`, with each path of `changes` set or removed.
    pub fn compose_tree(&self, base: &str, changes: &[(Vec<u8>, Option<Entry>)]) -> Result<String> {
        let index = self.temp_index()?;
        let env: [(&str, &OsStr); 1] = [("GIT_INDEX_FILE", index.0.as_os_str())];
        self.checked(&["read-tree", base], &env, None)?;
        let zero = "0".repeat(self.tree_id(base)?.len());
        let mut info = Vec::new();
        // Removals first, so that a file can take the place of a folder.
        for removal in [true, false] {
            for (path, entry) in changes {
                if entry.is_none() != removal {
                    continue;
                }
                match entry {
                    Some(e) => info.extend_from_slice(format!("{} {}\t", e.mode, e.id).as_bytes()),
                    None => info.extend_from_slice(format!("0 {zero}\t").as_bytes()),
                }
                info.extend_from_slice(path);
                info.push(0);
            }
        }
        self.checked(&["update-index", "-z", "--index-info"], &env, Some(&info))?;
        Ok(trimmed(self.checked(&["write-tree"], &env, None)?))
    }

    /// `git commit-tree` with a fixed author and committer. The same inputs give the same id.
    pub fn commit_tree(&self, new: &NewCommit<'_>) -> Result<String> {
        let mut args: Vec<String> = Vec::new();
        if let Some(encoding) = new.encoding {
            args.extend(["-c".into(), format!("i18n.commitEncoding={encoding}")]);
        } else {
            args.extend(["-c".into(), "i18n.commitEncoding=UTF-8".into()]);
        }
        args.extend([
            "commit-tree".into(),
            "--no-gpg-sign".into(),
            new.tree.into(),
        ]);
        for parent in new.parents {
            args.extend(["-p".into(), (*parent).into()]);
        }
        args.extend(["-F".into(), "-".into()]);
        let env: [(&str, &OsStr); 6] = [
            ("GIT_AUTHOR_NAME", OsStr::from_bytes(new.author_name)),
            ("GIT_AUTHOR_EMAIL", OsStr::from_bytes(new.author_email)),
            ("GIT_AUTHOR_DATE", OsStr::new(new.author_date)),
            ("GIT_COMMITTER_NAME", OsStr::new(new.committer_name)),
            ("GIT_COMMITTER_EMAIL", OsStr::new(new.committer_email)),
            ("GIT_COMMITTER_DATE", OsStr::new(new.committer_date)),
        ];
        Ok(trimmed(self.checked(&args, &env, Some(new.message))?))
    }
}

pub struct NewCommit<'a> {
    pub tree: &'a str,
    pub parents: &'a [&'a str],
    pub author_name: &'a [u8],
    pub author_email: &'a [u8],
    pub author_date: &'a str,
    pub committer_name: &'a str,
    pub committer_email: &'a str,
    pub committer_date: &'a str,
    pub encoding: Option<&'a str>,
    pub message: &'a [u8],
}

fn trimmed(bytes: Vec<u8>) -> String {
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    while text.ends_with('\n') {
        text.pop();
    }
    text
}

/// The oldest git that has `merge-tree --merge-base`.
const MINIMUM: (u32, u32) = (2, 40);

fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.strip_prefix("git version ")?.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.split(|c: char| !c.is_ascii_digit()).next()?;
    Some((major, minor.parse().ok()?))
}

fn check_version(text: &str) -> Result<()> {
    match parse_version(text.trim()) {
        Some(version) if version >= MINIMUM => Ok(()),
        _ => Err(Error::Usage(format!(
            "git {}.{} or newer is needed, found: {}",
            MINIMUM.0,
            MINIMUM.1,
            text.trim()
        ))),
    }
}

/// Refuse to start with a git that is too old.
pub fn require_version() -> Result<()> {
    let mut command = Command::new("git");
    unattended(&mut command);
    let out = command
        .arg("version")
        .output()
        .map_err(|e| Error::Other(format!("cannot run git: {e}")))?;
    check_version(&String::from_utf8_lossy(&out.stdout))
}

/// The lines of an `ls-remote` answer that are UTF-8. A ref named otherwise cannot be asked for
/// by its name again, so it is passed over, with a warning.
pub fn utf8_lines(output: &[u8]) -> Vec<String> {
    let mut lines = Vec::new();
    for line in output.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        match std::str::from_utf8(line) {
            Ok(line) => lines.push(line.to_string()),
            Err(_) => eprintln!(
                "arf-forks: warning: skipped a tag whose name is not UTF-8: {}",
                String::from_utf8_lossy(line.split(|&b| b == b'\t').next_back().unwrap_or(line))
                    .escape_default()
            ),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(check_version("git version 2.40.0").is_ok());
        assert!(check_version("git version 2.98.0\n").is_ok());
        assert!(check_version("git version 3.0.rc1").is_ok());
        assert!(check_version("git version 2.39.5").is_err());
        assert!(check_version("nonsense").is_err());
    }

    #[test]
    fn commit_objects_keep_raw_bytes() {
        let raw = b"tree abc\nparent def\nauthor J\xf6rg <j@x> 100 -0130\n\
committer C <c@x> 200 +0000\nencoding ISO-8859-1\n\nSubject\nline two\n\nBody \xf6\n";
        let c = CommitObject::parse("id", raw).unwrap();
        assert_eq!(c.author_name, b"J\xf6rg");
        assert_eq!(c.author_date, "100 -0130");
        assert_eq!(c.committer_name, b"C");
        assert_eq!(c.committer_email, b"c@x");
        assert_eq!(c.committer_time, 200);
        assert_eq!(c.encoding.as_deref(), Some("ISO-8859-1"));
        assert_eq!(c.message, b"Subject\nline two\n\nBody \xf6\n");
        assert_eq!(c.subject(), "Subject line two");
        assert!(CommitObject::parse("id", b"no blank line").is_err());
        assert!(CommitObject::parse("id", b"author broken 1 +0\n\nm").is_err());
    }
}
