//! A line whose shipped release cannot be told: nothing is composed from a guess.

use crate::fixture::{git_in, text, Fixture};
use serde_json::Value;

const SAYS: &str = "the first release of a line is made with adopt";

fn untag(f: &Fixture, name: &str) {
    git_in(
        &f.remote,
        &["update-ref", "-d", &format!("refs/tags/{name}")],
    );
}

fn stops(f: &Fixture, line: &str, args: &[&str]) {
    let run = f.exits(2, args);
    let start = format!("line {line} has no release yet");
    for part in [&start, SAYS] {
        assert!(run.err.contains(part), "{args:?}: {part}: {}", run.err);
    }
}

fn shown(f: &Fixture, line: &str) {
    let run = f.arf(&["status"]);
    let start = format!("line {line}: no release yet at ");
    assert!(run.out.contains(&start), "{}", run.out);
}

/// The head's release lost its tag: the release before it is not what the line ships.
#[test]
fn an_older_release_does_not_stand_in_and_adopt_goes_on() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.release("1.1");
    f.upstream_has("stable", "1.2", &[("VERSION", "1.2\n")]);
    untag(&f, "1.1-arf-1");

    shown(&f, "main");
    stops(&f, "main", &["plan"]);
    stops(&f, "main", &["plan", "--json"]);
    stops(&f, "main", &["candidate", "--tag", "1.2"]);
    stops(&f, "main", &["candidate", "--tag", "1.2", "--line", "main"]);
    let run = f.exits(6, &["verify", "--all"]);
    assert!(
        run.err.contains("head: main: ") && run.err.contains("no release names"),
        "{}",
        run.err
    );
    let (code, report) = f.report(&["candidate", "--tag", "1.2"]);
    assert_eq!(code, 2);
    assert_eq!(report["failure"]["kind"], "no-release", "{report:#}");

    f.git(&["checkout", "-q", "-b", "again", "patches"]);
    f.git(&["rebase", "-q", "arf/upstream/1.2"]);
    let (code, report) = f.report(&[
        "adopt", "--tag", "1.2", "--series", "again", "--line", "main",
    ]);
    assert_eq!(code, 0, "{report:#}");
    f.publish("1.2-arf-1");
    let status: Value = serde_json::from_str(&f.arf(&["status", "--json"]).out).unwrap();
    assert_eq!(text(&status["lines"][0]["release"]), "1.2-arf-1");
    f.ok(&["verify", "--release", "1.2-arf-1"]);
    f.exits(4, &["plan"]);
    f.exits(0, &["verify", "--all"]);
}

/// `next` without a release of its own does not borrow main's.
#[test]
fn a_next_line_that_lost_its_release_stops_too() {
    let f = Fixture::adopted();
    f.upstream_has("main", "3.0", &[]);
    f.release("3.0");
    f.upstream_has("main", "3.1", &[]);
    untag(&f, "3.0-arf-1");

    shown(&f, "next");
    stops(&f, "next", &["plan"]);
    stops(&f, "next", &["candidate", "--tag", "3.1"]);
    stops(&f, "next", &["candidate", "--tag", "3.1", "--line", "next"]);
}

#[test]
fn a_line_with_only_strays_stops_plan_and_candidate() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[]);
    untag(&f, "1.0-arf-1");
    let tree = git_in(&f.remote, &["rev-parse", "refs/heads/main^{tree}"]);
    let unrelated = git_in(&f.remote, &["commit-tree", "-m", "unrelated", &tree]);
    git_in(
        &f.remote,
        &["update-ref", "refs/tags/1.0-arf-1", &unrelated],
    );

    shown(&f, "main");
    stops(&f, "main", &["plan"]);
    stops(&f, "main", &["candidate", "--tag", "1.1"]);
    // Every one of them still says which tag it passed over, also when it then stops.
    for args in [
        &["plan"][..],
        &["candidate", "--tag", "1.1"],
        &[
            "adopt", "--tag", "1.1", "--series", "patches", "--line", "main",
        ],
    ] {
        let run = f.arf(args);
        let warning = "arf-forks: warning: stray tag 1.0-arf-1: ";
        assert_eq!(run.err.matches(warning).count(), 1, "{args:?}: {}", run.err);
    }
    // No next line yet, and nothing of main's to start it from.
    stops(&f, "main", &["candidate", "--tag", "1.1", "--line", "next"]);
}

/// A tag deleted further down does not unmake what was composed on top of it, whoever's the
/// files of the upstream tag below are.
#[test]
fn a_release_above_a_lost_one_still_verifies_and_goes_on() {
    for upstreams in [None, Some("AGENTS-override.md"), Some("AGENTS.md")] {
        let f = Fixture::adopted();
        let files: Vec<(&str, &str)> = upstreams.iter().map(|n| (*n, "upstream's\n")).collect();
        f.upstream_has("stable", "1.1", &files);
        f.release("1.1");
        f.upstream_has("stable", "1.2", &[("VERSION", "1.2\n")]);
        f.release("1.2");
        f.upstream_has("stable", "1.3", &[("VERSION", "1.3\n")]);
        untag(&f, "1.1-arf-1");

        f.ok(&["verify", "--release", "1.2-arf-1"]);
        f.ok(&["verify", "--all"]);
        f.ok(&["plan"]);
        f.release("1.3");
    }
}

/// The same right above the lost release: what `adopt` composes there has to hold.
#[test]
fn adopting_above_a_lost_release_tells_upstreams_files_from_ours() {
    for upstreams in ["AGENTS-override.md", "AGENTS.md"] {
        let f = Fixture::adopted();
        f.upstream_has("stable", "1.1", &[(upstreams, "upstream's\n")]);
        f.release("1.1");
        f.upstream_has("stable", "1.2", &[("VERSION", "1.2\n")]);
        let ours = |rev: &str| {
            ["AGENTS.md", "AGENTS-override.md"]
                .into_iter()
                .filter(|n| *n != upstreams)
                .find_map(|n| f.show(rev, n))
        };
        let before = ours("origin/main");
        untag(&f, "1.1-arf-1");

        f.git(&["checkout", "-q", "-b", "again", "patches"]);
        f.git(&["rebase", "-q", "arf/upstream/1.2"]);
        let (code, report) = f.report(&[
            "adopt", "--tag", "1.2", "--series", "again", "--line", "main",
        ]);
        assert_eq!(code, 0, "{report:#}");
        assert_eq!(ours(text(&report["commit"])), before, "{upstreams}");
        f.publish("1.2-arf-1");
        f.ok(&["verify", "--all"]);
    }
}
