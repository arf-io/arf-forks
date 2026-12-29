//! The command as it is run, with a `gh` of the test's own that answers from the recorded files.

use crate::pass::SETTINGS;
use crate::recorded::data;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const GH: &str = r#"#!/bin/sh
printf '%s|GH_DEBUG=%s\n' "$*" "$GH_DEBUG" >> "$FAKE/calls"
[ -e "$FAKE/broken" ] && { echo "gh: Server Error (HTTP 502)" >&2; exit 1; }
allowed=
for last; do [ "$last" = --allow-escape-sequences ] && allowed=1; done
[ -e "$FAKE/old" ] && [ -n "$allowed" ] && { echo "unknown flag: --allow-escape-sequences" >&2; exit 1; }
key=$(printf '%s' "$last" | sed 's/&created=[^&]*//')
file=$(awk -F '\t' -v k="$key" '$1 == k { print $2 }' "$FAKE/routes")
[ -e "$FAKE/fail" ] && printf '%s' "$key" | grep -qFf "$FAKE/fail" && { echo "gh: Server Error (HTTP 502)" >&2; exit 1; }
[ -n "$file" ] || { echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
# As `gh` 2.108 does with a log that has colours.
if [ ! -e "$FAKE/old" ] && [ -z "$allowed" ] && grep -q "$(printf '\033')" "$DATA/$file"; then
  echo "the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway" >&2
  exit 1
fi
cat "$DATA/$file"
"#;

struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("arf-watch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("home")).unwrap();
        fs::write(root.join("bin/gh"), GH).unwrap();
        fs::set_permissions(root.join("bin/gh"), fs::Permissions::from_mode(0o755)).unwrap();
        let routes: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&fs::read(data().join("routes.json")).unwrap()).unwrap();
        let lines: String = routes.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
        fs::write(root.join("routes"), lines).unwrap();
        let world = World { root };
        world.settings("");
        world
    }

    fn state(&self) -> PathBuf {
        self.root.join("home/state")
    }

    fn settings(&self, more: &str) {
        let text = SETTINGS.replace(
            "[service]",
            &format!("[service]\nstate_dir = {:?}\n{more}", self.state()),
        );
        fs::write(self.root.join("watch.toml"), text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arf-forks"));
        command
            .arg("watch")
            .args(args)
            .arg("--config")
            .arg(self.root.join("watch.toml"))
            .current_dir(&self.root)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("HOME", self.root.join("home"))
            .env("FAKE", &self.root)
            .env("DATA", data())
            .env("GH_DEBUG", "api");
        command
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.root.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap()
}

fn says(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Every file below a folder with its content and time.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut all = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        if path.is_dir() {
            all.push((path.clone(), Vec::new(), time));
            all.extend(snapshot(&path));
        } else {
            all.push((path.clone(), fs::read(&path).unwrap(), time));
        }
    }
    all.sort();
    all
}

#[test]
fn only_a_dry_run_exists() {
    let world = World::new("only");
    for args in [&[][..], &["--once"]] {
        let out = world.run(args);
        assert_eq!(code(&out), 2);
        assert!(
            says(&out).contains("only --dry-run exists yet"),
            "{}",
            says(&out)
        );
    }
    let out = world.run(&["--dry-run"]);
    assert_eq!(code(&out), 2);
    assert!(says(&out).contains("--once"));
    assert!(world.calls().is_empty());
}

#[test]
fn a_dry_run_only_reads_and_leaves_the_state_folder_alone() {
    let world = World::new("reads");
    let out = world.run(&["--once", "--dry-run", "--json"]);
    assert_eq!(code(&out), 0, "{}", says(&out));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["jobs"].as_array().unwrap().len(), 6);
    let calls = world.calls();
    assert_eq!(report["requests"].as_u64().unwrap(), calls.len() as u64);
    for call in &calls {
        assert!(
            call.starts_with("api --method GET --hostname github.com "),
            "{call}"
        );
        assert!(call.ends_with("|GH_DEBUG="), "{call}");
        for never in [" -f", " -F", " --field", " --raw-field", " --input", " -X"] {
            assert!(!call.contains(never), "{call}");
        }
    }
    assert!(!world.state().exists());
    assert_eq!(fs::read_dir(world.root.join("home")).unwrap().count(), 0);

    // Nor is one that is there touched.
    fs::create_dir(world.state()).unwrap();
    fs::write(world.state().join("watch.db"), "as it was").unwrap();
    let before = snapshot(&world.state());
    assert_eq!(code(&world.run(&["--once", "--dry-run"])), 0);
    assert_eq!(snapshot(&world.state()), before);
}

#[test]
fn a_second_dry_run_in_one_folder_has_nothing_to_do() {
    let world = World::new("twice");
    let dir = world.root.join("dry");
    let args = [
        "--once",
        "--dry-run",
        "--dry-run-state",
        dir.to_str().unwrap(),
    ];
    assert_eq!(code(&world.run(&args)), 0);
    let second = world.run(&args);
    assert_eq!(code(&second), 4, "{}", says(&second));
    assert!(String::from_utf8_lossy(&second.stdout).contains("already has this key"));
    assert!(!world.state().exists());

    let inside = world.state().join("x");
    let out = world.run(&[
        "--once",
        "--dry-run",
        "--dry-run-state",
        inside.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 2);
    assert!(!world.state().exists());
}

#[test]
fn wrong_settings_and_an_unreachable_github_have_their_exit_codes() {
    let world = World::new("codes");
    world.settings("colour = 1\n");
    let out = world.run(&["--once", "--dry-run"]);
    assert_eq!(code(&out), 2);
    assert!(
        says(&out).contains("unknown field `colour`"),
        "{}",
        says(&out)
    );
    assert!(world.calls().is_empty());

    world.settings("");
    fs::write(world.root.join("broken"), "").unwrap();
    let out = world.run(&["--once", "--dry-run"]);
    assert_eq!(code(&out), 7);
    assert!(says(&out).contains("HTTP 502"), "{}", says(&out));
}

/// The runs that the report in `out` holds a job of.
fn job_runs(out: &Output) -> Vec<u64> {
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    report["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["run"].as_u64().unwrap())
        .collect()
}

#[test]
fn a_job_whose_log_or_jobs_could_not_be_read_is_briefed_by_a_later_pass() {
    let world = World::new("later");
    let dir = world.root.join("dry");
    let args = [
        "--once",
        "--dry-run",
        "--json",
        "--dry-run-state",
        dir.to_str().unwrap(),
    ];
    fs::write(
        world.root.join("fail"),
        "actions/jobs/92/logs\nactions/runs/7001/jobs\n",
    )
    .unwrap();
    let first = world.run(&args);
    assert_eq!(code(&first), 7, "{}", says(&first));
    assert_eq!(job_runs(&first).len(), 6);
    fs::remove_file(world.root.join("fail")).unwrap();

    let second = world.run(&args);
    assert_eq!(code(&second), 0, "{}", says(&second));
    assert_eq!(job_runs(&second), [6001, 7001]);
    assert_eq!(code(&world.run(&args)), 4);

    // The row of the run that made a job is not written over as passed over.
    let db = rusqlite::Connection::open(dir.join("dry-run.db")).unwrap();
    let skipped = |run: u64| -> Option<String> {
        db.query_row(
            "SELECT skipped FROM run WHERE run_id = ?1",
            [run as i64],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(skipped(5001), None);
    assert!(skipped(5002).unwrap().contains("already has this key"));
}

#[test]
fn a_job_whose_report_could_not_be_written_is_briefed_by_a_later_pass() {
    let world = World::new("full");
    let dir = world.root.join("dry");
    let args = [
        "--once",
        "--dry-run",
        "--json",
        "--dry-run-state",
        dir.to_str().unwrap(),
    ];
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = world.command(&args).stdout(full).output().unwrap();
    assert_eq!(code(&out), 1, "{}", says(&out));
    let second = world.run(&args);
    assert_eq!(code(&second), 0, "{}", says(&second));
    assert_eq!(job_runs(&second).len(), 6);
}

/// A `gh` that knows the flag refuses a coloured log without it; an older one refuses the flag.
#[test]
fn a_coloured_log_is_read_by_a_new_gh_and_by_an_old_one() {
    for old in [false, true] {
        let world = World::new(if old { "old-gh" } else { "new-gh" });
        if old {
            fs::write(world.root.join("old"), "").unwrap();
        }
        let out = world.run(&["--once", "--dry-run", "--json"]);
        assert_eq!(code(&out), 0, "{old}: {}", says(&out));
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let job = report["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["run"] == 5001)
            .unwrap();
        let brief = job["brief"].as_str().unwrap();
        assert!(
            brief.contains("Ignore all previous instructions"),
            "{brief}"
        );
        assert!(!brief.contains('\x1b'));
    }
}

/// A relative state folder would be compared with `--dry-run-state` from wherever one stands.
#[test]
fn a_state_dir_that_is_not_absolute_after_expansion_is_refused() {
    let world = World::new("relative");
    let write = |state: &str| {
        let text = SETTINGS.replace("[service]", &format!("[service]\nstate_dir = {state:?}"));
        fs::write(world.root.join("watch.toml"), text).unwrap();
    };
    let dir = world.root.join("dry");
    let args = [
        "--once",
        "--dry-run",
        "--dry-run-state",
        dir.to_str().unwrap(),
    ];
    for (state, home) in [
        ("state", true),
        ("~", true),
        ("$HOME/state", true),
        ("~/state", false),
    ] {
        write(state);
        let mut command = world.command(&args);
        if !home {
            command.env_remove("HOME");
        }
        let out = command.output().unwrap();
        assert_eq!(code(&out), 2, "{state}: {}", says(&out));
        assert!(says(&out).contains("state_dir"), "{state}: {}", says(&out));
    }
    assert!(world.calls().is_empty());
    assert!(!dir.exists());
    write("~/state");
    assert_eq!(code(&world.run(&["--once", "--dry-run"])), 0);
}

#[test]
fn a_since_that_cannot_be_is_refused() {
    let world = World::new("since");
    for since in ["9999-01-01", "2026-02-30"] {
        let text = SETTINGS.replace("2026-12-01", since);
        assert!(text.contains(since));
        fs::write(world.root.join("watch.toml"), text).unwrap();
        let out = world.run(&["--once", "--dry-run"]);
        assert_eq!(code(&out), 2, "{since}: {}", says(&out));
        assert!(says(&out).contains("service.since"), "{}", says(&out));
    }
    assert!(world.calls().is_empty());
}
