//! Real repositories in a temporary folder: an upstream, a fork of it and the fork's remote.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

/// 2023-11-14 22:13:20 UTC; far enough from midnight that a few minutes keep the day.
pub const DATE: &str = "1700000000";

pub const AGENTS_OURS: &str = "Instructions of the fork.\n";

pub struct Fixture {
    pub root: PathBuf,
    pub upstream: PathBuf,
    pub fork: PathBuf,
    pub remote: PathBuf,
}

pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Keep the person's configuration and hooks away from the fixtures.
fn isolate(command: &mut Command) {
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Fixture Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.org")
        .env("GIT_AUTHOR_DATE", "@1600000000 +0200")
        .env("GIT_COMMITTER_NAME", "Fork Identity")
        .env("GIT_COMMITTER_EMAIL", "fork@example.org")
        .env("GIT_COMMITTER_DATE", "@1600000000 +0000")
        // The fixtures' upstream is a folder.
        .env("ARF_FORKS_ALLOW_LOCAL_UPSTREAM", "1")
        .env_remove("ARF_FORKS_UPSTREAM_URL");
}

fn finish(mut command: Command) -> Output {
    isolate(&mut command);
    command
        .stdin(Stdio::null())
        .output()
        .expect("the program runs")
}

pub fn git_in(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    let out = finish(command);
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

pub fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
}

/// Commit `files` on the branch that is checked out.
pub fn commit(dir: &Path, files: &[(&str, &str)], message: &str) -> String {
    write(dir, files);
    git_in(dir, &["add", "-A"]);
    git_in(dir, &["commit", "-q", "--allow-empty", "-m", message]);
    git_in(dir, &["rev-parse", "HEAD"])
}

/// `a.txt`: ten numbered lines, with `changes` applied by line number.
pub fn numbered(changes: &[(usize, &str)]) -> String {
    (1..=10)
        .map(|n| {
            changes
                .iter()
                .find(|(at, _)| *at == n)
                .map_or(format!("line {n}\n"), |(_, text)| format!("{text}\n"))
        })
        .collect()
}

impl Fixture {
    /// Upstream has 1.0 on `stable` and an older series' 0.9.5 made after it. The fork has a
    /// line `main` with its own files, and a series of two patches on 1.0 on `patches`.
    pub fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "arf-forks-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let f = Fixture {
            upstream: root.join("upstream"),
            fork: root.join("fork"),
            remote: root.join("remote.git"),
            root,
        };
        git_in(&f.root, &["init", "-q", "-b", "main", "upstream"]);
        commit(
            &f.upstream,
            &[("src/a.txt", &numbered(&[])), ("src/b.txt", "b\n")],
            "Start",
        );
        git_in(&f.upstream, &["branch", "stable"]);
        git_in(&f.upstream, &["branch", "old"]);
        f.upstream_release("stable", "1.0", &[("VERSION", "1.0\n")]);
        f.upstream_release("old", "0.9.5", &[("VERSION", "0.9.5\n")]);

        git_in(
            &f.root,
            &["init", "-q", "--bare", "-b", "main", "remote.git"],
        );
        git_in(&f.root, &["init", "-q", "-b", "work", "fork"]);
        git_in(
            &f.fork,
            &["remote", "add", "origin", f.remote.to_str().unwrap()],
        );
        git_in(
            &f.fork,
            &[
                "fetch",
                "-q",
                "--no-tags",
                f.upstream.to_str().unwrap(),
                "refs/tags/*:refs/arf/upstream/*",
            ],
        );
        f.start_line("1.0", &[]);

        git_in(
            &f.fork,
            &["checkout", "-q", "-b", "patches", "arf/upstream/1.0"],
        );
        commit(
            &f.fork,
            &[("patch.txt", "ours\n")],
            "Add our file\n\nWhy we do it.",
        );
        commit(
            &f.fork,
            &[("src/a.txt", &numbered(&[(5, "line five, ours")]))],
            "Change line 5",
        );
        git_in(&f.fork, &["checkout", "-q", "--detach", "main"]);
        f
    }

    /// Make `main` from an upstream tag with the fork's own files, and push it.
    pub fn start_line(&self, tag: &str, more: &[(&str, &str)]) {
        let tag = format!("arf/upstream/{tag}");
        git_in(&self.fork, &["checkout", "-q", "-B", "main", &tag]);
        let config = self.config();
        let mut files = vec![
            ("arf/fork.toml", config.as_str()),
            ("ARF-README.md", "# Our fork\n\n<!-- arf:changelog -->\n"),
            (".github/workflows/arf-ci.yml", "ci\n"),
        ];
        files.extend_from_slice(more);
        if more.is_empty() {
            files.push(("AGENTS.md", AGENTS_OURS));
        }
        commit(&self.fork, &files, "The fork's own files");
        git_in(&self.fork, &["push", "-q", "-f", "origin", "main"]);
    }

    pub fn config(&self) -> String {
        format!(
            r#"[fork]
name = "fixture"
[upstream]
url = "{}"
tags = '^\d+\.(alpha|beta|rc|\d+)(\.\d+)*$'
series = '^(\d+)\.'
[lines]
main = "main"
next = "next"
[identity]
name = "Fork Identity"
email = "fork@example.org"
[owned]
paths = ["ARF-README.md", "arf/", ".github/README.md", ".github/workflows/arf-*.yml"]
"#,
            self.upstream.display()
        )
    }

    /// A commit on an upstream branch, tagged.
    pub fn upstream_release(&self, branch: &str, tag: &str, files: &[(&str, &str)]) -> String {
        git_in(&self.upstream, &["checkout", "-q", branch]);
        let id = commit(&self.upstream, files, &format!("Release {tag}"));
        // One annotated tag among the lightweight ones, so that tags get peeled.
        if tag == "1.1" {
            git_in(&self.upstream, &["tag", "-a", "-m", "one point one", tag]);
        } else {
            git_in(&self.upstream, &["tag", tag]);
        }
        id
    }

    /// Release upstream and fetch the tag into the fork.
    pub fn upstream_has(&self, branch: &str, tag: &str, files: &[(&str, &str)]) -> String {
        let id = self.upstream_release(branch, tag, files);
        self.ok(&["fetch-upstream"]);
        id
    }

    pub fn git(&self, args: &[&str]) -> String {
        git_in(&self.fork, args)
    }

    pub fn arf_in(&self, dir: &Path, args: &[&str]) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arf-forks"));
        command.arg("-C").arg(dir).args(args);
        let out = finish(command);
        Run {
            code: out.status.code().expect("not killed"),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    pub fn arf(&self, args: &[&str]) -> Run {
        self.arf_in(&self.fork, args)
    }

    /// As `arf`, with variables set, or removed where the value is `None`.
    pub fn arf_env(&self, env: &[(&str, Option<&str>)], args: &[&str]) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arf-forks"));
        command.arg("-C").arg(&self.fork).args(args);
        isolate(&mut command);
        for (name, value) in env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let out = command
            .stdin(Stdio::null())
            .output()
            .expect("the program runs");
        Run {
            code: out.status.code().expect("not killed"),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// Run the program with a `git` first on `PATH` that runs `script` (with `$real`, the
    /// real one, and `$once`, a mark to act only once) and then, unless that ended it, git.
    pub fn arf_shim(&self, script: &str, args: &[&str]) -> Run {
        self.arf_shim_env(script, &[], args)
    }

    /// The same, with these variables set besides.
    pub fn arf_shim_env(&self, script: &str, env: &[(&str, Option<&str>)], args: &[&str]) -> Run {
        let dir = self.root.join("shim");
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("once"));
        let path = std::env::var("PATH").unwrap();
        let text = format!(
            "#!/bin/sh\nPATH='{path}'\nreal=$(command -v git)\nonce='{}'\n{script}\nexec \"$real\" \"$@\"\n",
            dir.join("once").display()
        );
        std::fs::write(dir.join("git"), text).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(dir.join("git"), mode).unwrap();
        let path = format!("{}:{path}", dir.display());
        let mut env = env.to_vec();
        env.push(("PATH", Some(&path)));
        self.arf_env(&env, args)
    }

    /// As `arf`, for a person whose git configuration is as unhelpful as it can be: it stays
    /// in place, where the other runs have none.
    pub fn arf_hostile(&self, args: &[&str]) -> Run {
        let attributes = self.root.join("hostile-attributes");
        std::fs::write(&attributes, "* merge=union -text\n").unwrap();
        let config = self.root.join("hostile-config");
        let text = format!(
            "[core]\n attributesFile = {}\n askPass = /bin/false\n autocrlf = true\n abbrev = 4\n \
             quotePath = false\n\
             [merge]\n renames = false\n conflictStyle = diff3\n default = union\n\
             [diff]\n renameLimit = 1\n noprefix = true\n algorithm = histogram\n\
             [push]\n gpgSign = true\n followTags = true\n default = matching\n\
             [commit]\n gpgSign = true\n[tag]\n gpgSign = true\n\
             [i18n]\n commitEncoding = ISO-8859-1\n logOutputEncoding = ISO-8859-1\n\
             [fetch]\n prune = true\n pruneTags = true\n\
             [log]\n showSignature = true\n decorate = full\n[format]\n pretty = oneline\n",
            attributes.display()
        );
        std::fs::write(&config, text).unwrap();
        let env = [
            ("GIT_CONFIG_GLOBAL", config.to_str()),
            ("GIT_ASKPASS", Some("/bin/false")),
        ];
        self.arf_env(&env, args)
    }

    pub fn exits(&self, code: i32, args: &[&str]) -> Run {
        let run = self.arf(args);
        assert_eq!(run.code, code, "{args:?}\n{}{}", run.out, run.err);
        run
    }

    pub fn ok(&self, args: &[&str]) -> Run {
        self.exits(0, args)
    }

    /// Run `candidate` or `adopt` and return the exit code and the JSON report.
    pub fn report(&self, args: &[&str]) -> (i32, Value) {
        let path = self.root.join("report.json");
        let _ = std::fs::remove_file(&path);
        let mut all = args.to_vec();
        let path_text = path.to_str().unwrap().to_string();
        all.extend(["--report", &path_text]);
        let run = self.arf(&all);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("no report: {}{}", run.out, run.err));
        (run.code, serde_json::from_str(&text).unwrap())
    }

    fn built(&self, args: &[&str]) -> Value {
        let (code, report) = self.report(args);
        assert_eq!(code, 0, "{report:#}");
        report
    }

    pub fn adopt(&self) -> Value {
        self.built(&[
            "adopt", "--tag", "1.0", "--series", "patches", "--line", "main", "--date", DATE,
        ])
    }

    /// The first release, published.
    pub fn adopted() -> Self {
        let f = Self::new();
        f.adopt();
        f.publish("1.0-arf-1");
        f
    }

    pub fn candidate(&self, tag: &str) -> Value {
        self.built(&["candidate", "--tag", tag, "--date", DATE])
    }

    pub fn publish(&self, release: &str) {
        self.ok(&["publish", "--release", release]);
    }

    /// Candidate and publish.
    pub fn release(&self, tag: &str) -> Value {
        let report = self.candidate(tag);
        self.publish(report["release"].as_str().unwrap());
        report
    }

    pub fn remote_refs(&self) -> String {
        git_in(
            &self.remote,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    }

    pub fn show(&self, rev: &str, path: &str) -> Option<String> {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&self.fork)
            .args(["show", &format!("{rev}:{path}")]);
        let out = finish(command);
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The tree of `rev` with some files written or (with `None`) removed.
    pub fn altered_tree(&self, rev: &str, files: &[(&str, Option<&str>)]) -> String {
        let index = self.root.join("tamper-index");
        let _ = std::fs::remove_file(&index);
        let run = |args: &[&str]| {
            let mut command = Command::new("git");
            command
                .arg("-C")
                .arg(&self.fork)
                .args(args)
                .env("GIT_INDEX_FILE", &index);
            let out = finish(command);
            assert!(out.status.success(), "{args:?}");
            String::from_utf8_lossy(&out.stdout).trim_end().to_string()
        };
        run(&["read-tree", rev]);
        for (path, content) in files {
            match content {
                Some(content) => {
                    let blob = self.root.join("tamper-blob");
                    std::fs::write(&blob, content).unwrap();
                    let id = run(&["hash-object", "-w", blob.to_str().unwrap()]);
                    run(&[
                        "update-index",
                        "--add",
                        "--cacheinfo",
                        &format!("100644,{id},{path}"),
                    ]);
                }
                None => {
                    run(&["update-index", "--force-remove", path]);
                }
            }
        }
        run(&["write-tree"])
    }

    /// A copy of the release commit `m` with another tree or other parents.
    pub fn forge(&self, m: &str, tree: &str, parents: &[&str]) -> String {
        let message = self.git(&["log", "-1", "--format=%B", m]);
        let date = self.git(&["log", "-1", "--format=@%ct +0000", m]);
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&self.fork)
            .args(["commit-tree", tree, "-m", &message]);
        for parent in parents {
            command.args(["-p", parent]);
        }
        isolate(&mut command);
        command
            .env("GIT_AUTHOR_NAME", "Fork Identity")
            .env("GIT_AUTHOR_EMAIL", "fork@example.org")
            .env("GIT_COMMITTER_DATE", date);
        let out = command.output().unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }
}

pub fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("not text: {value}"))
}
