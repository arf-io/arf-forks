//! Upstream tags come from upstream alone.

use crate::fixture::{commit, git_in, Fixture};
use serde_json::{json, Value};

/// A tag made in the fork, here and on its remote, on a commit of the maker's choice.
fn plant(f: &Fixture, tag: &str) -> String {
    f.git(&["checkout", "-q", "--detach", "arf/upstream/1.0"]);
    let evil = commit(&f.fork, &[("src/b.txt", "planted\n")], "Planted");
    f.git(&["checkout", "-q", "--detach", "main"]);
    f.git(&["tag", "-f", tag, &evil]);
    f.git(&["push", "-q", "-f", "origin", &format!("refs/tags/{tag}")]);
    evil
}

#[test]
fn a_tag_planted_in_the_fork_is_no_upstream_tag() {
    let f = Fixture::adopted();
    plant(&f, "1.1");
    f.ok(&["fetch-upstream"]);
    let run = f.arf(&["candidate", "--tag", "1.1"]);
    assert_eq!(run.code, 2, "{}{}", run.out, run.err);
    assert_eq!(f.ok(&["plan", "--json"]).out.trim(), "[]");
}

#[test]
fn an_upstream_tag_named_like_a_release_is_not_our_release() {
    let f = Fixture::adopted();
    f.upstream_release("stable", "1.1", &[("VERSION", "1.1\n")]);
    git_in(&f.upstream, &["tag", "1.1-arf-1", "1.1"]);
    let run = f.ok(&["fetch-upstream"]);
    assert!(run.err.contains("1.1-arf-1"), "no warning: {}", run.err);
    let plan: Value = serde_json::from_str(&f.ok(&["plan", "--json"]).out).unwrap();
    assert_eq!(
        plan,
        json!([{"tag": "1.1", "line": "main", "release": "1.1-arf-1", "previous": "1.0-arf-1"}])
    );
}

#[test]
fn an_unrelated_moving_tag_blocks_nothing() {
    let f = Fixture::new();
    git_in(&f.upstream, &["tag", "nightly", "stable"]);
    f.ok(&["fetch-upstream"]);
    git_in(&f.upstream, &["tag", "-f", "nightly", "old"]);
    f.ok(&["fetch-upstream"]);
}

#[test]
fn a_fork_tag_that_differs_from_upstreams_changes_nothing_and_stops_the_push() {
    let f = Fixture::adopted();
    let evil = plant(&f, "1.1");
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    let theirs = git_in(&f.upstream, &["rev-parse", "1.1^{commit}"]);
    let report = f.candidate("1.1");
    assert_eq!(report["upstream"], theirs.as_str());
    let series = report["series"].as_str().unwrap();
    assert_eq!(f.git(&["rev-parse", &format!("{series}~2")]), theirs);
    f.ok(&["verify", "--candidate", "1.1-arf-1"]);
    let before = f.remote_refs();
    let run = f.exits(7, &["publish", "--release", "1.1-arf-1"]);
    assert!(run.err.contains(&evil), "{}", run.err);
    assert_eq!(f.remote_refs(), before);
}

#[test]
fn only_matching_tags_are_fetched_and_only_into_their_own_namespace() {
    let f = Fixture::new();
    git_in(&f.upstream, &["tag", "nightly", "stable"]);
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    assert_eq!(f.git(&["for-each-ref", "refs/tags"]), "");
    let taken = f.git(&["for-each-ref", "--format=%(refname)", "refs/arf/upstream"]);
    assert_eq!(
        taken,
        "refs/arf/upstream/0.9.5\nrefs/arf/upstream/1.0\nrefs/arf/upstream/1.1"
    );
}

#[test]
fn a_moved_upstream_tag_is_reported_and_taken_only_when_named() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    let commit_of =
        |tag: &str| f.git(&["rev-parse", &format!("refs/arf/upstream/{tag}^{{commit}}")]);
    let (released, plain) = (commit_of("1.0"), commit_of("0.9.5"));
    let elsewhere = git_in(&f.upstream, &["rev-parse", "old"]);
    let stable = git_in(&f.upstream, &["rev-parse", "stable"]);
    git_in(&f.upstream, &["tag", "-f", "1.0", "old"]);
    git_in(
        &f.upstream,
        &["tag", "-f", "-a", "-m", "again", "0.9.5", "stable"],
    );
    f.upstream_release("stable", "1.2", &[("VERSION", "1.2\n")]);

    let run = f.exits(2, &["fetch-upstream"]);
    for part in [
        "upstream-tag-moved: tag 1.0 ",
        &format!("from {released} to {elsewhere}"),
        "a release of 1.0 exists: 1.0-arf-1",
        "upstream-tag-moved: tag 0.9.5 ",
        &format!("from {plain} to {stable}"),
        "no release of 0.9.5 exists",
    ] {
        assert!(run.err.contains(part), "{part}: {}", run.err);
    }
    assert_eq!(commit_of("1.0"), released);
    assert_eq!(commit_of("0.9.5"), plain);
    // The new one came all the same.
    commit_of("1.2");

    let run = f.exits(2, &["fetch-upstream", "--accept-moved", "1.0"]);
    assert!(!run.err.contains("tag 1.0 "), "{}", run.err);
    assert_eq!(commit_of("1.0"), elsewhere);
    assert_eq!(commit_of("0.9.5"), plain);
    f.ok(&["fetch-upstream", "--accept-moved", "0.9.5"]);
    assert_eq!(commit_of("0.9.5"), stable);
    f.ok(&["fetch-upstream"]);
}

#[test]
fn a_tag_made_anew_on_the_same_commit_has_not_moved() {
    let f = Fixture::new();
    git_in(
        &f.upstream,
        &["tag", "-f", "-a", "-m", "annotated now", "1.0", "1.0"],
    );
    f.ok(&["fetch-upstream"]);
}

/// A release whose upstream tag was moved past its series is one no longer; a series on the
/// new commit is adopted to go on.
#[test]
fn a_moved_and_accepted_tag_orphans_its_release_and_adopt_goes_on() {
    let f = Fixture::adopted();
    // Upstream replaces 1.0 by a commit on top of it.
    git_in(&f.upstream, &["checkout", "-q", "stable"]);
    commit(
        &f.upstream,
        &[("VERSION", "1.0 again\n")],
        "Release 1.0 again",
    );
    git_in(&f.upstream, &["tag", "-f", "1.0"]);
    f.upstream_release("stable", "1.1", &[("src/b.txt", "new\n")]);
    let old = f.git(&["rev-parse", "arf/upstream/1.0"]);
    f.ok(&["fetch-upstream", "--accept-moved", "1.0"]);

    let run = f.exits(2, &["series", "--release", "1.0-arf-1"]);
    assert!(run.err.contains("1.0-arf-1 is a stray tag"), "{}", run.err);
    let run = f.exits(6, &["verify", "--all"]);
    assert!(
        run.err
            .contains("stray: 1.0-arf-1: upstream tag 1.0 is not in the history"),
        "{}",
        run.err
    );
    f.git(&["checkout", "-q", "-b", "again", "patches"]);
    f.git(&["rebase", "-q", "--onto", "arf/upstream/1.1", &old]);
    let (code, report) = f.report(&[
        "adopt", "--tag", "1.1", "--series", "again", "--line", "main",
    ]);
    assert_eq!(code, 0, "{report:#}");
    f.publish("1.1-arf-1");
    let listed = f.ok(&["series", "--release", "1.1-arf-1"]);
    assert_eq!(listed.out.lines().count(), 2, "{}", listed.out);
}

/// Moved to an earlier commit, the tag is still in the series' history: the release stays
/// one, and its series starts where its message says.
#[test]
fn a_tag_moved_backwards_keeps_the_series_of_its_release() {
    let f = Fixture::adopted();
    f.upstream_release("stable", "1.1", &[("VERSION", "1.1\n")]);
    git_in(&f.upstream, &["tag", "-f", "1.0", "1.0^"]);
    f.ok(&["fetch-upstream", "--accept-moved", "1.0"]);
    let listed = f.ok(&["series", "--release", "1.0-arf-1"]);
    assert_eq!(listed.out.lines().count(), 2, "{}", listed.out);
    let report = f.candidate("1.1");
    assert_eq!(report["commits"].as_array().unwrap().len(), 2, "{report:#}");
}

#[test]
fn releases_are_what_the_remote_has() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.release("1.1");
    let main = |args: &[&str]| -> Value {
        let status: Value = serde_json::from_str(&f.arf(args).out).unwrap();
        status["lines"][0]["release"].clone()
    };
    let commit = git_in(&f.remote, &["rev-parse", "refs/tags/1.1-arf-1"]);

    // Taken away on the remote; what is here counts only without the sync.
    git_in(&f.remote, &["update-ref", "-d", "refs/tags/1.1-arf-1"]);
    assert_eq!(main(&["--no-sync", "status", "--json"]), "1.1-arf-1");
    assert_eq!(main(&["status", "--json"]), Value::Null);
    assert_eq!(f.git(&["for-each-ref", "refs/arf/releases/1.1-arf-1"]), "");
    // A tag of this clone alone is nobody's release.
    assert_eq!(f.git(&["rev-parse", "1.1-arf-1"]), commit);
    // And made again, by someone else.
    git_in(&f.remote, &["update-ref", "refs/tags/1.1-arf-1", &commit]);
    assert_eq!(main(&["--no-sync", "status", "--json"]), Value::Null);
    assert_eq!(main(&["status", "--json"]), "1.1-arf-1");

    f.git(&["remote", "set-url", "origin", "/nowhere"]);
    f.exits(7, &["status"]);
    f.arf(&["--no-sync", "status"]);
    f.exits(4, &["--no-sync", "status"]);
    f.git(&["remote", "remove", "origin"]);
    let run = f.exits(2, &["status"]);
    assert!(run.err.contains("no remote origin"), "{}", run.err);
}

#[test]
fn a_release_of_an_unknown_upstream_tag_is_reported() {
    let f = Fixture::adopted();
    // On the release commit of main: it has two parents and is on a line.
    let head = git_in(&f.remote, &["rev-parse", "refs/heads/main"]);
    git_in(&f.remote, &["update-ref", "refs/tags/9.9-arf-1", &head]);
    let text = "release of an unknown upstream tag";
    let run = f.exits(4, &["status"]);
    assert!(
        run.out.contains(&format!("stray tag 9.9-arf-1: {text}")),
        "{}",
        run.out
    );
    for args in [
        &["verify", "--all"][..],
        &["verify", "--release", "9.9-arf-1"],
    ] {
        let run = f.exits(6, args);
        assert!(
            run.err.contains(&format!("stray: 9.9-arf-1: {text}")),
            "{}",
            run.err
        );
    }
}
