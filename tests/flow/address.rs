//! The address the program fetches upstream from.

use crate::fixture::{commit, git_in, Fixture, Run};

const VARIABLE: &str = "ARF_FORKS_ALLOW_LOCAL_UPSTREAM";
const PIN: &str = "ARF_FORKS_UPSTREAM_URL";

/// A commit whose settings name `url`, for `--config-from`.
fn settings_with(f: &Fixture, url: &str) -> String {
    let text = f.config().replace(&f.upstream.display().to_string(), url);
    f.git(&["checkout", "-q", "--detach", "main"]);
    let id = commit(&f.fork, &[("arf/fork.toml", &text)], "Another address");
    f.git(&["checkout", "-q", "main"]);
    id
}

fn refused(run: &Run, what: &str) {
    assert_eq!(run.code, 2, "{what}: {}{}", run.out, run.err);
    assert!(run.err.contains("upstream.url"), "{what}: {}", run.err);
}

#[test]
fn only_https_without_the_test_variable() {
    let f = Fixture::new();
    let path = f.upstream.display().to_string();
    let marker = f.root.join("ran");
    let ext = format!("ext::sh -c touch% {}", marker.display());
    let file = format!("file://{path}");
    for url in [
        "ssh://git@host.invalid/x.git",
        "git://host.invalid/x.git",
        "git@host.invalid:x.git",
        "http://host.invalid/x.git",
        &ext,
        &path,
        &file,
        "https://",
    ] {
        let from = settings_with(&f, url);
        let args = ["--no-sync", "--config-from", &from, "fetch-upstream"];
        // Without the variable and with another value of it than "1".
        for value in [None, Some("yes")] {
            refused(&f.arf_env(&[(VARIABLE, value)], &args), url);
        }
    }
    // The variable permits folders and file://, and nothing else.
    for url in [
        "ssh://git@host.invalid/x.git",
        "git://host.invalid/x.git",
        &ext,
        "../upstream",
    ] {
        let from = settings_with(&f, url);
        refused(
            &f.arf(&["--no-sync", "--config-from", &from, "fetch-upstream"]),
            url,
        );
    }
    assert!(!marker.exists());
    let from = settings_with(&f, &file);
    f.ok(&["--config-from", &from, "fetch-upstream"]);
}

#[test]
fn the_callers_pin_has_to_agree_with_the_settings() {
    let f = Fixture::new();
    let url = f.upstream.display().to_string();
    let other = "https://host.invalid/other.git";

    f.ok(&["--upstream-url", &url, "fetch-upstream"]);
    assert_eq!(f.arf_env(&[(PIN, Some(&url))], &["fetch-upstream"]).code, 0);
    for run in [
        f.arf(&["--upstream-url", other, "fetch-upstream"]),
        f.arf_env(&[(PIN, Some(other))], &["fetch-upstream"]),
        f.arf_env(&[(PIN, Some(""))], &["fetch-upstream"]),
    ] {
        assert_eq!(run.code, 2, "{}{}", run.out, run.err);
        assert!(run.err.contains("upstream-url-differs"), "{}", run.err);
        assert!(run.err.contains(&url), "{}", run.err);
    }
    let run = f.arf(&["--upstream-url", other, "fetch-upstream"]);
    assert!(run.err.contains(other), "{}", run.err);
    // The option wins over the variable.
    let run = f.arf_env(
        &[(PIN, Some(other))],
        &["--upstream-url", &url, "fetch-upstream"],
    );
    assert_eq!(run.code, 0, "{}", run.err);
    // A command that does not use the address does not ask.
    // Nothing is released yet, so 4: it answered.
    f.exits(4, &["--upstream-url", other, "status"]);
}

/// A rewrite of addresses in the person's configuration must not choose where upstream is.
#[test]
fn the_persons_configuration_does_not_redirect_the_upstream_fetch() {
    let f = Fixture::new();
    let url = f.upstream.display().to_string();
    let other = f.root.join("other");
    git_in(&f.root, &["clone", "-q", &url, "other"]);
    git_in(&other, &["tag", "-f", "1.1", "HEAD"]);
    let settings = f.root.join("person.gitconfig");
    std::fs::write(
        &settings,
        format!("[url \"{}\"]\n\tinsteadOf = {url}\n", other.display()),
    )
    .unwrap();
    let settings = settings.display().to_string();
    let key = format!("url.{}.insteadOf", other.display());
    let taken = || f.git(&["for-each-ref", "refs/arf/upstream/1.1"]);

    for env in [
        &[("GIT_CONFIG_GLOBAL", Some(settings.as_str()))][..],
        &[
            ("GIT_CONFIG_COUNT", Some("1")),
            ("GIT_CONFIG_KEY_0", Some(key.as_str())),
            ("GIT_CONFIG_VALUE_0", Some(url.as_str())),
        ],
    ] {
        // The rewrite is real: a plain git that has it lists the other repository's tag.
        let mut plain = std::process::Command::new("git");
        plain
            .args(["ls-remote", "--tags", &url])
            .current_dir(&f.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        for (name, value) in env {
            plain.env(name, value.unwrap());
        }
        let listed = plain.output().unwrap();
        assert!(String::from_utf8_lossy(&listed.stdout).contains("refs/tags/1.1"));

        let run = f.arf_env(env, &["fetch-upstream"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(taken(), "");
    }
}
