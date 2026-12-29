//! A release is what a line's history says it is, not a tag name.

use crate::fixture::{git_in, Fixture};
use serde_json::{json, Value};

/// A tag made on the fork's remote by someone who may create tags there.
fn plant(f: &Fixture, name: &str, commit: &str) {
    git_in(
        &f.remote,
        &["update-ref", &format!("refs/tags/{name}"), commit],
    );
}

fn planned(f: &Fixture) -> Value {
    serde_json::from_str(&f.ok(&["plan", "--json"]).out).unwrap()
}

/// 1.1 is offered as the first build on top of 1.0-arf-1, and the tag is called a stray.
fn harmless(f: &Fixture, stray: &str, why: &str) {
    assert_eq!(
        planned(f),
        json!([{"tag": "1.1", "line": "main", "release": "1.1-arf-1", "previous": "1.0-arf-1"}])
    );
    let warning = format!("arf-forks: warning: stray tag {stray}: ");
    let run = f.ok(&["plan"]);
    assert_eq!(run.err.matches(&warning).count(), 1, "{}", run.err);
    let status = f.arf(&["status"]);
    assert!(status.out.contains("1.0-arf-1 at"), "{}", status.out);
    let line = format!("stray tag {stray}: ");
    let line = status.out.lines().find(|l| l.starts_with(&line));
    assert!(line.is_some_and(|l| l.contains(why)), "{}", status.out);
    let run = f.exits(6, &["verify", "--all"]);
    assert!(
        run.err.contains(&format!("stray: {stray}: ")),
        "{}",
        run.err
    );
    assert!(run.err.contains(why), "{}", run.err);
    assert_eq!(run.err.matches("\n  ").count(), 1, "{}", run.err);
}

fn shipped_and_new() -> Fixture {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f
}

#[test]
fn a_tag_planted_on_an_unrelated_commit() {
    let f = shipped_and_new();
    let tree = git_in(&f.remote, &["rev-parse", "refs/heads/main^{tree}"]);
    let unrelated = git_in(&f.remote, &["commit-tree", "-m", "unrelated", &tree]);
    plant(&f, "1.1-arf-1", &unrelated);
    harmless(&f, "1.1-arf-1", "not on the first-parent chain of a line");

    // It is in the way of that name, and only of that.
    assert_eq!(f.candidate("1.1")["release"], "1.1-arf-1");
    let before = f.remote_refs();
    let run = f.exits(7, &["publish", "--release", "1.1-arf-1"]);
    assert!(
        run.err.contains("a stray tag 1.1-arf-1 is in the way"),
        "{}",
        run.err
    );
    assert_eq!(f.remote_refs(), before);
}

#[test]
fn a_tag_planted_on_a_commit_of_a_line_that_is_no_release() {
    let f = shipped_and_new();
    // A commit of the fork's own on top of the release.
    let tree = git_in(&f.remote, &["rev-parse", "refs/heads/main^{tree}"]);
    let own = git_in(
        &f.remote,
        &["commit-tree", "-p", "refs/heads/main", "-m", "own", &tree],
    );
    git_in(&f.remote, &["update-ref", "refs/heads/main", &own]);
    plant(&f, "1.1-arf-7", &own);
    harmless(&f, "1.1-arf-7", "does not have two parents");
    assert_eq!(f.candidate("1.1")["release"], "1.1-arf-1");
    f.ok(&["publish", "--release", "1.1-arf-1"]);
}

#[test]
fn a_second_name_on_a_release_commit() {
    let f = shipped_and_new();
    plant(&f, "1.0-arf-9", "refs/heads/main");
    harmless(&f, "1.0-arf-9", "its commit records the release 1.0-arf-1");
    // Build numbers are unaffected.
    assert_eq!(f.candidate("1.0")["release"], "1.0-arf-2");
}

#[test]
fn a_tag_that_is_no_commit() {
    let f = shipped_and_new();
    plant(&f, "1.1-arf-1", "refs/heads/main^{tree}");
    harmless(&f, "1.1-arf-1", "does not name a commit");
}

#[test]
fn a_tag_released_on_next_and_later_on_main_counts_across_both() {
    let f = Fixture::adopted();
    f.upstream_has("main", "3.0", &[("VERSION", "3.0\n")]);
    assert_eq!(f.release("3.0")["release"], "3.0-arf-1");
    let (code, report) = f.report(&["candidate", "--tag", "3.0", "--line", "main"]);
    assert_eq!(code, 0, "{report:#}");
    assert_eq!(report["release"], "3.0-arf-2");
    f.ok(&["publish", "--release", "3.0-arf-2"]);
    f.ok(&["verify", "--all"]);
    let status: Value = serde_json::from_str(&f.arf(&["status", "--json"]).out).unwrap();
    assert_eq!(status["lines"][0]["release"], "3.0-arf-2");
    assert_eq!(status["lines"][1]["release"], "3.0-arf-1");
    assert_eq!(status["strays"], json!([]));
}
