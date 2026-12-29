//! `.github/workflows/release.yml` builds the binary the forks' workflows run with a token that
//! can write. These tests hold the file to its boundary: the job that builds can write nothing,
//! and the job that can write runs nothing of the project.

use std::path::Path;

fn text() -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/release.yml");
    std::fs::read_to_string(file).unwrap()
}

/// The lines of one job: from its key under `jobs:` to the next key of that depth.
pub fn job(text: &str, name: &str) -> Vec<String> {
    let key = format!("  {name}:");
    let lines: Vec<&str> = text.lines().collect();
    let from = lines
        .iter()
        .position(|l| *l == key)
        .expect("the job is there");
    lines[from + 1..]
        .iter()
        .take_while(|l| l.is_empty() || l.starts_with("   ") || l.starts_with("    "))
        .map(|l| l.to_string())
        .collect()
}

pub fn code(lines: &[String]) -> Vec<&str> {
    lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

#[test]
fn it_starts_by_hand_only() {
    let text = text();
    let from = text.find("\non:\n").expect("a trigger");
    let to = text.find("\npermissions:").expect("permissions");
    let triggers: Vec<&str> = text[from + 5..to]
        .lines()
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .collect();
    assert_eq!(triggers, ["  workflow_dispatch:"]);
    for other in [
        "pull_request",
        "push:",
        "schedule",
        "workflow_run",
        "workflow_call",
    ] {
        assert!(!text.contains(other), "{other}");
    }
}

#[test]
fn nothing_is_allowed_that_a_job_does_not_name() {
    assert!(text().contains("\npermissions: {}\n"));
}

#[test]
fn only_the_publishing_job_can_write() {
    let text = text();
    let all: Vec<String> = text.lines().map(str::to_string).collect();
    let writes: Vec<&str> = code(&all)
        .into_iter()
        .filter(|l| l.contains("write"))
        .collect();
    assert_eq!(writes, ["contents: write"]);
    let build = job(&text, "build");
    let publish = job(&text, "publish");
    assert!(code(&build).contains(&"contents: read"));
    assert!(!code(&build).iter().any(|l| l.contains("write")));
    assert!(code(&publish).contains(&"contents: write"));
    assert!(code(&publish).contains(&"actions: read"));
    assert!(code(&publish).contains(&"needs: build"));
}

#[test]
fn the_job_that_can_write_runs_nothing_of_the_project() {
    let text = text();
    let publish = job(&text, "publish");
    for word in [
        "uses:",
        "checkout",
        "cargo",
        "git clone",
        "container:",
        "curl",
        "wget",
        "bash -c",
        "eval",
        "source ",
    ] {
        assert!(
            !code(&publish).iter().any(|l| l.contains(word)),
            "the publishing job has `{word}`"
        );
    }
    // what it does run: three commands of gh, and the checksum
    let commands: Vec<&str> = code(&publish)
        .into_iter()
        .filter(|l| l.contains("gh ") || l.starts_with("sha256sum"))
        .collect();
    assert_eq!(commands.len(), 4, "{commands:?}");
    assert!(commands[0].starts_with("is=$(gh api \"repos/$GITHUB_REPOSITORY/commits/$GITHUB_SHA\""));
    assert!(commands[1].starts_with("run: gh run download \"$GITHUB_RUN_ID\""));
    assert_eq!(commands[2], "sha256sum --check --strict SHA256SUMS");
    assert!(commands[3].starts_with("gh release create \"$VERSION\""));
    assert!(commands[3].contains("--target \"$GITHUB_SHA\""));
}

#[test]
fn the_job_that_builds_holds_no_credential_after_the_checkout() {
    let text = text();
    let build = job(&text, "build");
    assert!(code(&build).contains(&"persist-credentials: false"));
    for word in ["GH_TOKEN", "github.token", "secrets."] {
        assert!(!build.iter().any(|l| l.contains(word)), "{word}");
    }
    assert!(!text.contains("secrets."));
}

#[test]
fn every_action_is_named_by_its_commit() {
    let text = text();
    let used: Vec<&str> = text.lines().filter(|l| l.contains("uses:")).collect();
    assert_eq!(used.len(), 2);
    for line in used {
        let at = line.split_once('@').expect("a version").1;
        let id = at.split_whitespace().next().unwrap();
        assert!(
            id.len() == 40 && id.chars().all(|c| c.is_ascii_hexdigit()),
            "{line}"
        );
        assert!(line.trim_start().starts_with("- uses: actions/"), "{line}");
    }
}

#[test]
fn what_the_person_types_reaches_no_script_as_text() {
    let text = text();
    let typed: Vec<&str> = text.lines().filter(|l| l.contains("inputs.")).collect();
    assert_eq!(typed, ["      VERSION: ${{ inputs.version }}"]);
    // every other expression is the token, in the same place
    let expressions: Vec<&str> = text.lines().filter(|l| l.contains("${{")).collect();
    assert_eq!(
        expressions,
        [
            "      GH_TOKEN: ${{ github.token }}",
            "      VERSION: ${{ inputs.version }}"
        ]
    );
}

#[test]
fn a_version_is_checked_from_its_first_character_to_its_last() {
    let text = text();
    let pattern = r"^v[0-9]{4}\.[0-9]{2}\.[0-9]{2}(\.[0-9]+)?$";
    assert!(text.contains(&format!("[[ $VERSION =~ {pattern} ]] ||")));
    assert!(text.contains("[[ $GITHUB_REF == refs/heads/main ]] ||"));
    let checked = regex::Regex::new(pattern).unwrap();
    for good in ["v2026.12.29", "v2026.12.29.2", "v2027.01.01.10"] {
        assert!(checked.is_match(good), "{good}");
    }
    for bad in [
        "2026.12.29",
        "v2026.12.29-rc.1",
        "v2026.12.29.",
        "v2026.12.29 --prerelease",
        "v2026.12.29\n--target x",
        "v26.12.29",
        "",
    ] {
        assert!(!checked.is_match(bad), "{bad:?}");
    }
    // the check comes before anything is fetched or published
    let publish = job(&text, "publish");
    let lines = code(&publish);
    let at = |word: &str| lines.iter().position(|l| l.contains(word)).expect(word);
    assert!(at("$VERSION =~") < at("gh run download"));
    assert!(at("sha256sum --check") < at("gh release create"));
}

#[test]
fn the_version_must_be_the_one_that_main_says_it_is() {
    let text = text();
    let publish = job(&text, "publish");
    let lines = code(&publish);
    let at = |word: &str| lines.iter().position(|l| l.contains(word)).expect(word);
    // typed text is compared as text, never as a pattern
    assert!(lines.contains(
        &r#"[[ $is == "arf-forks ${VERSION#v}" ]] || { echo "main is \"$is\", not arf-forks ${VERSION#v}"; exit 2; }"#
    ));
    assert!(
        at("$VERSION =~") < at("$is =="),
        "its form is checked first"
    );
    assert!(at("$is ==") < at("gh run download"));
}

#[test]
fn the_two_files_are_told_apart_in_any_language_of_the_runner() {
    let text = text();
    assert!(text.contains(
        r#"test "$(ls | LC_ALL=C sort | tr '\n' ' ')" = "SHA256SUMS arf-forks-x86_64-linux ""#
    ));
    assert!(!text.contains("ls | sort"));
}

#[test]
fn a_build_that_does_not_know_its_commit_is_not_packed() {
    let text = text();
    let build = job(&text, "build");
    let lines = code(&build);
    let at = |word: &str| lines.iter().position(|l| l.contains(word)).expect(word);
    assert!(at("cargo build --release --locked") < at("grep -v -e unknown -e dirty"));
    assert!(at("grep -v -e unknown -e dirty") < at("sha256sum arf-forks-x86_64-linux"));
    assert!(lines.contains(&"container: archlinux:base-devel"));
}
