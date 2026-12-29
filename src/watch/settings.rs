//! `watch.toml`, the service's own settings (`docs/watcher.md` 6.1).

use crate::error::{Error, Result};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnCi {
    Report,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxKind {
    Microvm,
    Container,
    Systemd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Fork,
    Watched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Coverage {
    Measured,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Publish {
    Auto,
    Hold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PublishAdapted {
    Hold,
    Gated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CiChange {
    Hold,
    Allow,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Service {
    pub state_dir: String,
    pub poll_runs_minutes: u64,
    pub poll_upstream_minutes: u64,
    /// Empty: the first start.
    pub since: String,
    pub max_jobs: u32,
    pub attempts: u32,
    pub daily_agent_launches: u32,
    pub keep_held_days: u32,
    pub log_bytes: usize,
    /// The jobs whose log is read and whose brief is written in one pass.
    pub max_briefs: u32,
}

impl Default for Service {
    fn default() -> Self {
        Service {
            state_dir: "~/.local/state/arf-forks-watch".into(),
            poll_runs_minutes: 10,
            poll_upstream_minutes: 60,
            since: String::new(),
            max_jobs: 1,
            attempts: 1,
            daily_agent_launches: 3,
            keep_held_days: 14,
            log_bytes: 200_000,
            max_briefs: 40,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Github {
    pub owners: Vec<String>,
    /// No default; 0 means not set. Needed once the service uses its App.
    pub watcher_app_id: u64,
    pub watcher_key: String,
    pub publisher_socket: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Agent {
    pub command: Vec<String>,
    pub model: String,
    pub timeout_minutes: u64,
    pub own_ci: OwnCi,
}

impl Default for Agent {
    fn default() -> Self {
        Agent {
            command: vec!["claude".into(), "--print".into()],
            model: "opus".into(),
            timeout_minutes: 240,
            own_ci: OwnCi::Report,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ModelProxy {
    pub credential: String,
    pub requests_per_job: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Sandbox {
    pub kind: SandboxKind,
    pub image: String,
    pub package_cache: String,
    pub cpus: u32,
    pub memory_gb: u32,
    pub disk_gb: u32,
}

impl Default for Sandbox {
    fn default() -> Self {
        Sandbox {
            kind: SandboxKind::Microvm,
            image: String::new(),
            package_cache: String::new(),
            cpus: 8,
            memory_gb: 16,
            disk_gb: 60,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Vm {
    #[serde(rename = "where")]
    pub place: String,
    pub timeout_minutes: u64,
}

impl Default for Vm {
    fn default() -> Self {
        Vm {
            place: String::new(),
            timeout_minutes: 60,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Notify {
    pub kind: String,
}

impl Default for Notify {
    fn default() -> Self {
        Notify {
            kind: "file".into(),
        }
    }
}

/// One `[[repo]]`: only what differs, or a fork.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    /// `owner/name`.
    pub name: String,
    #[serde(default = "watched")]
    pub role: Role,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub upstream_url: String,
    #[serde(default = "build_script")]
    pub build: String,
    #[serde(default = "test_script")]
    pub test: String,
    #[serde(default = "test_paths")]
    pub test_paths: Vec<String>,
    #[serde(default = "measured")]
    pub coverage: Coverage,
    #[serde(default = "coverage_min")]
    pub coverage_min: u32,
    #[serde(default = "required_checks")]
    pub required_checks: Vec<String>,
    #[serde(default = "auto")]
    pub publish: Publish,
    #[serde(default = "hold_adapted")]
    pub publish_adapted: PublishAdapted,
    #[serde(default = "hold_ci")]
    pub upstream_ci_change: CiChange,
    #[serde(default)]
    pub vm_script: String,
    #[serde(default)]
    pub vm_image: String,
    #[serde(default = "yes")]
    pub vm_required: bool,
    /// Unset: the agent section's `own_ci`.
    pub own_ci: Option<OwnCi>,
}

fn watched() -> Role {
    Role::Watched
}
fn yes() -> bool {
    true
}
fn build_script() -> String {
    "arf/build.sh".into()
}
fn test_script() -> String {
    "arf/test.sh".into()
}
fn test_paths() -> Vec<String> {
    vec!["tests/".into()]
}
fn measured() -> Coverage {
    Coverage::Measured
}
fn coverage_min() -> u32 {
    70
}
fn required_checks() -> Vec<String> {
    vec!["build".into()]
}
fn auto() -> Publish {
    Publish::Auto
}
fn hold_adapted() -> PublishAdapted {
    PublishAdapted::Hold
}
fn hold_ci() -> CiChange {
    CiChange::Hold
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    pub service: Service,
    pub github: Github,
    pub agent: Agent,
    pub model_proxy: ModelProxy,
    pub sandbox: Sandbox,
    pub vm: Vm,
    pub notify: Notify,
    #[serde(rename = "repo")]
    pub repos: Vec<Repo>,
}

/// The characters GitHub allows in the name of an account or a repository.
pub fn is_name(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part.starts_with('-')
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// `owner/name`.
pub fn is_full_name(name: &str) -> bool {
    name.split_once('/')
        .is_some_and(|(o, n)| is_name(o) && is_name(n))
}

/// A time as GitHub writes it, from `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SSZ`.
pub fn timestamp(text: &str) -> Option<String> {
    let shape = "0000-00-00T00:00:00Z";
    let full = match text.len() {
        10 => format!("{text}T00:00:00Z"),
        _ => text.to_string(),
    };
    let fits = full.len() == shape.len()
        && full.bytes().zip(shape.bytes()).all(|(c, s)| match s {
            b'0' => c.is_ascii_digit(),
            _ => c == s,
        });
    if !fits {
        return None;
    }
    let number = |from: usize, to: usize| full[from..to].parse::<u32>().unwrap_or(99);
    let (year, month) = (number(0, 4), number(5, 7));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let ok = (1..=12).contains(&month)
        && (1..=days).contains(&number(8, 10))
        && number(11, 13) < 24
        && number(14, 16) < 60
        && number(17, 19) < 61;
    ok.then_some(full)
}

impl Settings {
    pub fn parse(text: &str) -> Result<Self> {
        let bad = |m: String| Error::Config(format!("watch.toml: {m}"));
        let settings: Settings = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
        settings.check().map_err(bad)?;
        Ok(settings)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Config(format!("cannot read {}: {e}", path.display())))?;
        Self::parse(&text)
    }

    fn check(&self) -> std::result::Result<(), String> {
        let s = &self.service;
        if !s.since.is_empty() && timestamp(&s.since).is_none() {
            return Err("service.since is not YYYY-MM-DD or YYYY-MM-DDTHH:MM:SSZ".into());
        }
        if s.state_dir.trim().is_empty() {
            return Err("service.state_dir is empty".into());
        }
        // A relative one would be another folder from each place the program is run in.
        if !self.state_dir().is_absolute() {
            return Err(
                "service.state_dir must be an absolute path, or begin with ~/ where HOME is one"
                    .into(),
            );
        }
        for (key, value) in [
            ("max_jobs", u64::from(s.max_jobs)),
            ("log_bytes", s.log_bytes as u64),
            ("max_briefs", u64::from(s.max_briefs)),
            ("poll_runs_minutes", s.poll_runs_minutes),
            ("poll_upstream_minutes", s.poll_upstream_minutes),
        ] {
            if value == 0 {
                return Err(format!("service.{key} must not be 0"));
            }
        }
        if s.log_bytes > 10_000_000 {
            return Err("service.log_bytes is over 10000000".into());
        }
        if s.max_briefs > 1000 {
            return Err("service.max_briefs is over 1000".into());
        }
        if self.github.owners.is_empty() {
            return Err("github.owners is empty: nothing would be watched".into());
        }
        if let Some(wrong) = self.github.owners.iter().find(|o| !is_name(o)) {
            return Err(format!("github.owners: not an account name: {wrong:?}"));
        }
        if self.agent.command.is_empty() {
            return Err("agent.command is empty".into());
        }
        let mut seen = BTreeSet::new();
        for repo in &self.repos {
            let name = &repo.name;
            if !is_full_name(name) {
                return Err(format!("repo.name is not owner/name: {name:?}"));
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(format!("repo {name} is registered twice"));
            }
            if repo.role == Role::Fork
                && !repo
                    .upstream_url
                    .strip_prefix("https://")
                    .is_some_and(|rest| !rest.is_empty())
            {
                return Err(format!(
                    "repo {name}: a fork needs upstream_url, beginning with https://"
                ));
            }
            if repo.required_checks.is_empty() {
                return Err(format!("repo {name}: required_checks must not be empty"));
            }
            if repo.coverage_min > 100 {
                return Err(format!("repo {name}: coverage_min is over 100"));
            }
        }
        Ok(())
    }

    /// `state_dir` with a leading `~` made the home folder.
    pub fn state_dir(&self) -> PathBuf {
        expand(&self.service.state_dir)
    }
}

fn expand(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Where the settings are when `--config` names none.
pub fn default_path() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .ok_or_else(|| Error::Config("no HOME; give --config".into()))?;
    Ok(base.join("arf-forks").join("watch.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of 6.1, with made-up names.
    const FULL: &str = r#"
[service]
state_dir = "~/.local/state/arf-forks-watch"
poll_runs_minutes = 10
poll_upstream_minutes = 60
since = ""
max_jobs = 1
attempts = 1
daily_agent_launches = 3
keep_held_days = 14
log_bytes = 200000
max_briefs = 40

[github]
owners = ["example-org"]
watcher_app_id = 0
watcher_key = "watcher-key"
publisher_socket = "/run/arf-forks-publisher.sock"

[agent]
command = ["claude", "--print"]
model = "opus"
timeout_minutes = 240
own_ci = "report"

[model_proxy]
credential = "model-key"
requests_per_job = 0

[sandbox]
kind = "microvm"
image = ""
package_cache = ""
cpus = 8
memory_gb = 16
disk_gb = 60

[vm]
where = ""
timeout_minutes = 60

[notify]
kind = "file"

[[repo]]
name = "example-org/widget"
role = "fork"
enabled = true
upstream_url = "https://upstream.example/widget.git"
build = "arf/build.sh"
test = "arf/test.sh"
test_paths = ["tests/"]
coverage = "measured"
coverage_min = 70
required_checks = ["build"]
publish = "auto"
publish_adapted = "hold"
upstream_ci_change = "hold"
vm_script = ""
vm_image = ""
vm_required = true
own_ci = "report"
"#;

    fn refused(text: &str) -> String {
        match Settings::parse(text) {
            Err(e @ Error::Config(_)) => e.to_string(),
            other => panic!("expected a configuration error, got {other:?}"),
        }
    }

    #[test]
    fn the_design_example_is_read() {
        let s = Settings::parse(FULL).unwrap();
        assert_eq!(s.repos[0].role, Role::Fork);
        assert_eq!(s.service.log_bytes, 200_000);
    }

    #[test]
    fn defaults_are_those_of_the_design() {
        let s = Settings::parse("[github]\nowners = [\"example-org\"]\n").unwrap();
        assert_eq!(s.service.daily_agent_launches, 3);
        assert_eq!(s.service.max_jobs, 1);
        assert_eq!(s.agent.own_ci, OwnCi::Report);
    }

    #[test]
    fn an_unknown_key_is_refused_wherever_it_stands() {
        for (from, to) in [
            ("[service]", "colour = 1\n[service]"),
            ("max_jobs = 1", "max_job = 1"),
            ("owners =", "owner = 1\nowners ="),
            ("cpus = 8", "cpu = 8"),
            ("vm_required = true", "vm_require = true"),
            ("[notify]", "[notice]\n[notify]"),
        ] {
            let text = FULL.replace(from, to);
            assert_ne!(text, FULL);
            assert!(refused(&text).contains("unknown field"), "{to}");
        }
    }

    #[test]
    fn wrong_values_are_refused() {
        for (from, to) in [
            ("owners = [\"example-org\"]", "owners = []"),
            ("owners = [\"example-org\"]", "owners = [\"../x\"]"),
            ("since = \"\"", "since = \"yesterday\""),
            ("kind = \"microvm\"", "kind = \"chroot\""),
            ("own_ci = \"report\"", "own_ci = \"fix\""),
            ("max_jobs = 1", "max_jobs = 0"),
            ("log_bytes = 200000", "log_bytes = 0"),
            ("example-org/widget", "widget"),
            (
                "https://upstream.example/widget.git",
                "git://upstream.example/w",
            ),
            ("required_checks = [\"build\"]", "required_checks = []"),
            ("coverage_min = 70", "coverage_min = 101"),
        ] {
            let text = FULL.replace(from, to);
            assert_ne!(text, FULL, "{from}");
            refused(&text);
        }
    }

    #[test]
    fn a_repository_registered_twice_is_refused() {
        let text = format!("{FULL}\n[[repo]]\nname = \"Example-Org/Widget\"\n");
        assert!(refused(&text).contains("twice"));
    }

    #[test]
    fn times() {
        assert_eq!(
            timestamp("2026-12-01").as_deref(),
            Some("2026-12-01T00:00:00Z")
        );
        assert!(timestamp("2026-12-01T10:20:30Z").is_some());
        for wrong in ["2026-13-01", "2026-12-01 10:20:30", "12/01/2026", ""] {
            assert!(timestamp(wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn a_day_the_month_does_not_have_is_no_time() {
        for day in [
            "2026-02-29",
            "2026-02-30",
            "2026-04-31",
            "2100-02-29",
            "2026-01-00",
        ] {
            assert_eq!(timestamp(day), None, "{day}");
        }
        for day in [
            "2024-02-29",
            "2000-02-29",
            "2026-02-28",
            "2026-04-30",
            "2026-12-31",
        ] {
            assert!(timestamp(day).is_some(), "{day}");
        }
    }
}
