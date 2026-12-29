//! adopt, candidate, publish.

use crate::fixture::{commit, git_in, numbered, text, Fixture, AGENTS_OURS, DATE};

const CHANGELOG_DAY: &str = "2023-11-14";

#[test]
fn adopt_verify_publish() {
    let f = Fixture::new();
    let report = f.adopt();
    assert_eq!(report["release"], "1.0-arf-1");
    assert_eq!(report["line"], "main");
    let (m, p1, s) = (
        text(&report["commit"]),
        text(&report["head"]),
        text(&report["series"]),
    );
    // Nothing but the candidate ref changed.
    assert_eq!(f.git(&["rev-parse", "refs/arf/candidates/1.0-arf-1"]), m);
    assert_eq!(f.git(&["rev-parse", "main"]), p1);
    assert_eq!(f.git(&["tag", "--list", "*arf*"]), "");

    f.ok(&["verify", "--candidate", "1.0-arf-1"]);
    let before = f.remote_refs();
    let dry = f.ok(&["publish", "--release", "1.0-arf-1", "--dry-run"]);
    assert!(dry.out.starts_with("would publish"), "{}", dry.out);
    assert_eq!(f.remote_refs(), before);

    f.ok(&["publish", "--release", "1.0-arf-1", "--expect", m]);
    assert_eq!(git_in(&f.remote, &["rev-parse", "refs/heads/main"]), m);
    assert_eq!(git_in(&f.remote, &["rev-parse", "refs/tags/1.0-arf-1"]), m);
    // The local branch is not checked out, so it follows.
    assert_eq!(f.git(&["rev-parse", "main"]), m);
    assert_eq!(f.git(&["rev-parse", "refs/tags/1.0-arf-1"]), m);

    assert_eq!(f.git(&["rev-parse", &format!("{m}^1")]), p1);
    assert_eq!(f.git(&["rev-parse", &format!("{m}^2")]), s);
    assert_eq!(
        f.git(&["log", "--first-parent", "--format=%s", "-2", "main"]),
        "Release 1.0-arf-1\nThe fork's own files"
    );
    assert_eq!(
        f.git(&["log", "--format=%s", &format!("arf/upstream/1.0..{m}^2")]),
        "Change line 5\nAdd our file"
    );
    let upstream = f.git(&["rev-parse", "arf/upstream/1.0"]);
    assert_eq!(
        f.git(&["log", "-1", "--format=%B", m]),
        format!(
            "Release 1.0-arf-1\n\nUpstream: 1.0 ({upstream})\nSeries: 2 commits ({s})\n\
             Line: main\nPrevious: none"
        )
    );
    assert_eq!(
        f.git(&["log", "-1", "--format=%an <%ae> %cn <%ce> %at %ct", m]),
        "Fork Identity <fork@example.org> Fork Identity <fork@example.org> 1700000000 1700000000"
    );
    assert_eq!(f.show(m, "AGENTS.md").unwrap(), AGENTS_OURS);
    assert_eq!(
        f.show(m, "src/a.txt").unwrap(),
        numbered(&[(5, "line five, ours")])
    );
    assert_eq!(f.show(m, ".github/workflows/arf-ci.yml").unwrap(), "ci\n");
    f.ok(&["verify", "--release", "1.0-arf-1"]);
    f.ok(&["verify", "--all"]);

    // A second release of this line is not an adoption.
    let again = f.arf(&[
        "adopt", "--tag", "1.0", "--series", "patches", "--line", "main",
    ]);
    assert_eq!(again.code, 2, "{}", again.err);
}

#[test]
fn a_new_stable_tag_replays_the_same_way_each_time() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "b, newer\n")]);
    let status = f.ok(&["status"]);
    assert!(
        status
            .out
            .contains("new 1.1 -> line main, next build 1.1-arf-1"),
        "{}",
        status.out
    );

    let first = f.candidate("1.1");
    let second = f.candidate("1.1");
    for key in ["series", "commit", "tree", "head"] {
        assert_eq!(first[key], second[key], "{key}");
    }
    let later = f
        .report(&["candidate", "--tag", "1.1", "--date", "1700000060"])
        .1;
    assert_eq!(first["series"], later["series"]);
    assert_eq!(first["tree"], later["tree"]);
    assert_ne!(first["commit"], later["commit"]);
    // The last one stands as the candidate.
    let again = f.candidate("1.1");
    assert_eq!(again["commit"], first["commit"]);

    // Author and message are kept; the committer is the fork at the author's date.
    let s = text(&first["series"]);
    assert_eq!(
        f.git(&[
            "log",
            "-1",
            "--format=%an %ae %ad|%cn %cd|%B",
            "--date=raw",
            &format!("{s}~1")
        ]),
        "Fixture Author author@example.org 1600000000 +0200|Fork Identity 1600000000 +0200|\
         Add our file\n\nWhy we do it."
    );
    assert_eq!(first["previous"], "1.0-arf-1");
    assert_eq!(first["commits"][0]["changed"], false);

    let old_head = git_in(&f.remote, &["rev-parse", "refs/heads/main"]);
    f.publish("1.1-arf-1");
    let new_head = git_in(&f.remote, &["rev-parse", "refs/heads/main"]);
    assert_eq!(new_head, text(&first["commit"]));
    git_in(
        &f.remote,
        &["merge-base", "--is-ancestor", &old_head, &new_head],
    );
    f.ok(&["verify", "--all"]);
    assert_eq!(f.exits(4, &["status"]).code, 4);

    let listed = f.ok(&["series", "--release", "1.1-arf-1"]);
    let lines: Vec<&str> = listed.out.lines().collect();
    assert!(
        lines[0].starts_with("1 ") && lines[0].ends_with("Add our file"),
        "{}",
        listed.out
    );
    assert!(lines[1].ends_with("Change line 5"));
    let diff = f.ok(&[
        "series",
        "--release",
        "1.1-arf-1",
        "--range-diff",
        "1.0-arf-1",
    ]);
    assert!(
        diff.out.contains(" = ") && diff.out.contains("Change line 5"),
        "{}",
        diff.out
    );
}

#[test]
fn a_development_tag_goes_to_next() {
    let f = Fixture::adopted();
    f.upstream_has("main", "2.alpha", &[("src/b.txt", "two\n")]);
    let main_head = f.git(&["rev-parse", "main"]);
    let report = f.candidate("2.alpha");
    assert_eq!(report["line"], "next");
    assert_eq!(report["head"], main_head.as_str());
    assert_eq!(report["previous"], "1.0-arf-1");
    f.publish("2.alpha-arf-1");
    let next = git_in(&f.remote, &["rev-parse", "refs/heads/next"]);
    assert_eq!(next, text(&report["commit"]));
    assert_eq!(
        git_in(&f.remote, &["rev-parse", "refs/heads/main"]),
        main_head
    );

    f.upstream_has("main", "2.beta", &[("src/b.txt", "two, beta\n")]);
    let report = f.candidate("2.beta");
    assert_eq!(report["line"], "next");
    assert_eq!(report["head"], next.as_str());
    assert_eq!(report["previous"], "2.alpha-arf-1");
    f.publish("2.beta-arf-1");
    f.ok(&["verify", "--all"]);
    assert_eq!(
        f.git(&["log", "--first-parent", "--format=%s", "-3", "origin/next"]),
        "Release 2.beta-arf-1\nRelease 2.alpha-arf-1\nRelease 1.0-arf-1"
    );

    // main moves past next: next then carries main's series on top of its own head.
    let next = f.git(&["rev-parse", "origin/next"]);
    f.upstream_has("stable", "3.0", &[("VERSION", "3.0\n")]);
    // A new series: main enters it only when a person says so.
    f.ok(&["candidate", "--tag", "3.0", "--line", "main"]);
    f.publish("3.0-arf-1");
    f.upstream_has("main", "2.rc", &[("src/b.txt", "two, rc\n")]);
    let report = f
        .report(&["candidate", "--tag", "2.rc", "--line", "next"])
        .1;
    assert_eq!(report["previous"], "3.0-arf-1", "{report:#}");
    assert_eq!(report["head"], next.as_str());
    f.ok(&["verify", "--candidate", "2.rc-arf-1"]);
}

#[test]
fn an_older_series_is_ignored_and_a_released_tag_is_not_new() {
    let f = Fixture::adopted();
    let status = f.exits(4, &["status", "--json"]);
    let status: serde_json::Value = serde_json::from_str(&status.out).unwrap();
    for tag in status["tags"].as_array().unwrap() {
        assert_eq!(tag["new"], false, "{tag}");
    }
    let (code, report) = f.report(&["candidate", "--tag", "0.9.5"]);
    assert_eq!(code, 4);
    assert_eq!(report["failure"]["kind"], "nothing-to-do");
    assert_eq!(
        f.git(&["for-each-ref", "refs/arf/candidates"])
            .lines()
            .count(),
        1
    );
    // A tag that is not upstream's, and one that is not there.
    f.exits(2, &["candidate", "--tag", "1.0-arf-1"]);
    f.exits(2, &["candidate", "--tag", "7.0"]);
    // A person may ask for it all the same.
    let report = f
        .report(&["candidate", "--tag", "0.9.5", "--line", "main"])
        .1;
    assert_eq!(report["release"], "0.9.5-arf-1", "{report:#}");
}

#[test]
fn a_conflict_names_the_patch_and_the_file_and_leaves_nothing() {
    let f = Fixture::adopted();
    f.upstream_has(
        "stable",
        "1.1",
        &[("src/a.txt", &numbered(&[(5, "line five, theirs")]))],
    );
    let refs = f.git(&["for-each-ref"]);
    let (code, report) = f.report(&["candidate", "--tag", "1.1"]);
    assert_eq!(code, 3, "{report:#}");
    let conflict = &report["failure"]["conflict"];
    assert_eq!(report["failure"]["kind"], "conflict");
    assert_eq!(conflict["position"], 2);
    assert_eq!(conflict["total"], 2);
    assert_eq!(conflict["subject"], "Change line 5");
    assert_eq!(
        conflict["commit"],
        f.git(&["rev-parse", "patches"]).as_str()
    );
    assert_eq!(conflict["files"], serde_json::json!(["src/a.txt"]));
    assert!(report["commit"].is_null());
    assert_eq!(f.git(&["for-each-ref"]), refs);
}

#[test]
fn a_patch_upstream_has_is_dropped() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("patch.txt", "ours\n")]);
    let report = f.candidate("1.1");
    assert_eq!(report["dropped"].as_array().unwrap().len(), 1, "{report:#}");
    assert_eq!(report["dropped"][0]["subject"], "Add our file");
    assert_eq!(report["commits"].as_array().unwrap().len(), 1);
    let readme = f.show(text(&report["commit"]), "ARF-README.md").unwrap();
    assert!(
        readme.contains("upstream 1.1; 1 patch, replayed\n"),
        "{readme}"
    );
    // The release before it has two.
    assert!(readme.contains("upstream 1.0; 2 patches\n"), "{readme}");
    let message = f.git(&["log", "-1", "--format=%B", text(&report["commit"])]);
    assert!(message.contains("\nSeries: 1 commit ("), "{message}");
    f.ok(&["verify", "--candidate", "1.1-arf-1"]);
    // Published, it reads back like any other.
    f.publish("1.1-arf-1");
    f.exits(4, &["status"]);
    f.ok(&["verify", "--all"]);
}

#[test]
fn a_series_handed_in() {
    let f = Fixture::adopted();
    f.upstream_has(
        "stable",
        "1.1",
        &[("src/a.txt", &numbered(&[(5, "line five, theirs")]))],
    );
    f.git(&["checkout", "-q", "-b", "adapted", "arf/upstream/1.1"]);
    commit(
        &f.fork,
        &[("patch.txt", "ours\n")],
        "Add our file\n\nWhy we do it.",
    );
    commit(
        &f.fork,
        &[("src/a.txt", &numbered(&[(5, "both")]))],
        "Change line 5",
    );
    let good = f.git(&["rev-parse", "HEAD"]);
    let report = f
        .report(&["candidate", "--tag", "1.1", "--series", "adapted"])
        .1;
    assert_eq!(report["series"], good.as_str(), "{report:#}");
    assert_eq!(report["commits"][0]["changed"], false);
    assert_eq!(report["commits"][1]["changed"], true);
    assert_eq!(
        report["commits"][1]["old"],
        f.git(&["rev-parse", "patches"]).as_str()
    );
    f.ok(&["verify", "--candidate", "1.1-arf-1"]);

    // With a merge commit.
    f.git(&["checkout", "-q", "-b", "merged", "adapted"]);
    f.git(&[
        "merge", "-q", "--no-ff", "-m", "A merge", "patches", "-s", "ours",
    ]);
    let (code, report) = f.report(&["candidate", "--tag", "1.1", "--series", "merged"]);
    assert_eq!(code, 6);
    assert_eq!(report["failure"]["kind"], "not-linear");
    assert!(
        text(&report["failure"]["message"]).contains("merge"),
        "{report:#}"
    );

    // Not on top of the tag.
    let (code, report) = f.report(&["candidate", "--tag", "1.1", "--series", "patches"]);
    assert_eq!(code, 6);
    assert_eq!(report["failure"]["kind"], "not-linear");

    // Touching a file the fork owns, or the agents file.
    for path in ["arf/extra", "AGENTS.md"] {
        f.git(&["checkout", "-q", "-B", "owns", "adapted"]);
        commit(&f.fork, &[(path, "x\n")], "Reach into the fork's files");
        let (code, report) = f.report(&["candidate", "--tag", "1.1", "--series", "owns"]);
        assert_eq!(code, 5);
        assert_eq!(report["failure"]["kind"], "owned-in-series");
        assert_eq!(report["failure"]["paths"], serde_json::json!([path]));
    }
}

#[test]
fn build_numbers() {
    let f = Fixture::new();
    f.adopt();
    f.publish("1.0-arf-1");
    // The floor comes from the configuration on the line's head.
    f.git(&["checkout", "-q", "main"]);
    let config = format!("{}[release.first_build]\n\"1.1\" = 8\n", f.config());
    commit(&f.fork, &[("arf/fork.toml", &config)], "A floor for 1.1");
    f.git(&["push", "-q", "origin", "main"]);
    f.git(&["checkout", "-q", "--detach"]);
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    assert_eq!(f.release("1.1")["release"], "1.1-arf-8");
    let second = f.release("1.1");
    assert_eq!(second["release"], "1.1-arf-9");
    assert_eq!(second["previous"], "1.1-arf-8");
    f.ok(&["verify", "--all"]);
}

#[test]
fn the_agents_file_moves_aside_for_upstreams() {
    let f = Fixture::adopted();
    let files = |m: &str| (f.show(m, "AGENTS.md"), f.show(m, "AGENTS-override.md"));
    let ours = Some(AGENTS_OURS.to_string());
    let theirs = Some("Upstream's.\n".to_string());

    f.upstream_has("stable", "1.1", &[("AGENTS.md", "Upstream's.\n")]);
    let report = f.release("1.1");
    assert_eq!(
        files(text(&report["commit"])),
        (theirs.clone(), ours.clone())
    );

    f.upstream_has("stable", "1.2", &[("src/b.txt", "new\n")]);
    let report = f.release("1.2");
    assert_eq!(files(text(&report["commit"])), (theirs, ours.clone()));

    // Upstream takes its file away again: ours moves back.
    git_in(&f.upstream, &["checkout", "-q", "stable"]);
    git_in(&f.upstream, &["rm", "-q", "AGENTS.md"]);
    f.upstream_has("stable", "1.3", &[]);
    let report = f.release("1.3");
    assert_eq!(files(text(&report["commit"])), (ours, None));
    f.ok(&["verify", "--all"]);
}

#[test]
fn the_first_release_does_not_take_upstreams_agents_file_for_ours() {
    let f = Fixture::new();
    f.upstream_has("stable", "1.1", &[("AGENTS.md", "Upstream's.\n")]);
    // A line cut from 1.1 carries upstream's file and none of ours.
    f.start_line("1.1", &[("note", "not owned, not agents\n")]);
    f.git(&["checkout", "-q", "-B", "patches11", "arf/upstream/1.1"]);
    commit(&f.fork, &[("patch.txt", "ours\n")], "Add our file");
    f.git(&["checkout", "-q", "--detach"]);
    let report = f.report(&[
        "adopt",
        "--tag",
        "1.1",
        "--series",
        "patches11",
        "--line",
        "main",
        "--build",
        "3",
    ]);
    assert_eq!(report.1["release"], "1.1-arf-3", "{:#}", report.1);
    let m = text(&report.1["commit"]);
    assert_eq!(f.show(m, "AGENTS.md").unwrap(), "Upstream's.\n");
    assert_eq!(f.show(m, "AGENTS-override.md"), None);
    f.ok(&["verify", "--candidate", "1.1-arf-3"]);
}

#[test]
fn an_owned_path_in_upstream_is_an_error() {
    let f = Fixture::adopted();
    f.upstream_has(
        "stable",
        "1.1",
        &[(".github/workflows/arf-theirs.yml", "x\n")],
    );
    let (code, report) = f.report(&["candidate", "--tag", "1.1"]);
    assert_eq!(code, 5, "{report:#}");
    assert_eq!(report["failure"]["kind"], "owned-collision");
    assert_eq!(
        report["failure"]["paths"],
        serde_json::json!([".github/workflows/arf-theirs.yml"])
    );
    assert_eq!(
        f.git(&["for-each-ref", "refs/arf/candidates"])
            .lines()
            .count(),
        1
    );
}

#[test]
fn the_change_log_is_newest_first_and_needs_its_marker() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    f.release("1.1");
    // A change next to our line: the patch-id differs.
    f.upstream_has(
        "stable",
        "1.2",
        &[("src/a.txt", &numbered(&[(3, "line three, theirs")]))],
    );
    f.release("1.2");
    let report = f
        .report(&[
            "candidate",
            "--tag",
            "1.2",
            "--date",
            DATE,
            "--note",
            "rebuilt for a new library",
        ])
        .1;
    f.publish("1.2-arf-2");
    let readme = f.show(text(&report["commit"]), "ARF-README.md").unwrap();
    let day = CHANGELOG_DAY;
    assert_eq!(
        readme,
        format!(
            "# Our fork\n\n<!-- arf:changelog -->\n\
             - **1.2-arf-2** ({day}): upstream 1.2; 2 patches, rebuilt for a new library\n\
             - **1.2-arf-1** ({day}): upstream 1.2; 2 patches, replayed\n\
             - **1.1-arf-1** ({day}): upstream 1.1; 2 patches, carried unchanged\n\
             - **1.0-arf-1** ({day}): upstream 1.0; 2 patches\n"
        )
    );
    f.ok(&["verify", "--all"]);
    for note in [
        "two\nlines",
        "ask @someone",
        "see #1",
        "a `b`",
        "[x]",
        "<b>",
    ] {
        let run = f.exits(2, &["candidate", "--tag", "1.2", "--note", note]);
        assert!(
            run.err.contains("--note may not hold"),
            "{note}: {}",
            run.err
        );
    }
    f.ok(&[
        "candidate",
        "--tag",
        "1.2",
        "--note",
        "for Ren\u{e9} (again)",
    ]);

    f.git(&["checkout", "-q", "-B", "main", "origin/main"]);
    commit(
        &f.fork,
        &[("ARF-README.md", "# Our fork\n")],
        "Lose the marker",
    );
    f.git(&["push", "-q", "origin", "main"]);
    let (code, report) = f.report(&["candidate", "--tag", "1.2"]);
    assert_eq!(code, 2, "{report:#}");
    assert!(text(&report["failure"]["message"]).contains("arf:changelog"));
}

#[test]
fn publish_refuses_and_pushes_nothing() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    let report = f.candidate("1.1");
    let m = text(&report["commit"]).to_string();
    let head = text(&report["head"]).to_string();
    let refused = |args: &[&str], why: &str| {
        let before = f.remote_refs();
        let run = f.exits(7, args);
        assert!(run.err.contains(why), "{}", run.err);
        assert_eq!(f.remote_refs(), before, "{why}");
    };
    let publish = ["publish", "--release", "1.1-arf-1"];

    refused(
        &["publish", "--release", "1.1-arf-1", "--expect", &head],
        "not the expected",
    );

    // The remote refuses the tag alone: the atomic push must leave the line too.
    let hook = f.remote.join("hooks/update");
    std::fs::write(&hook, "#!/bin/sh\ncase $1 in refs/tags/*) exit 1;; esac\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    refused(&publish, "refused");
    std::fs::remove_file(&hook).unwrap();

    git_in(&f.remote, &["update-ref", "refs/tags/1.1-arf-1", &head]);
    refused(&publish, "a stray tag 1.1-arf-1 is in the way");
    git_in(&f.remote, &["update-ref", "-d", "refs/tags/1.1-arf-1"]);

    // The line moves behind our back.
    let moved = git_in(
        &f.remote,
        &[
            "commit-tree",
            "-p",
            &head,
            "-m",
            "moved",
            &format!("{head}^{{tree}}"),
        ],
    );
    git_in(&f.remote, &["update-ref", "refs/heads/main", &moved]);
    refused(&publish, "the line moved since this candidate was composed");
    // As when it moves between the sync and the push.
    let unsynced = ["--no-sync", "publish", "--release", "1.1-arf-1"];
    refused(&unsynced, "moved");
    // Also when it moved backwards, where a plain push would fast-forward.
    let back = git_in(&f.remote, &["rev-parse", &format!("{head}^1")]);
    git_in(&f.remote, &["update-ref", "refs/heads/main", &back]);
    refused(&unsynced, "moved");
    git_in(&f.remote, &["update-ref", "refs/heads/main", &head]);

    // A checked-out branch is left alone.
    f.git(&["checkout", "-q", "main"]);
    let run = f.ok(&publish);
    assert!(run.err.contains("checked out"), "{}", run.err);
    assert_eq!(f.git(&["rev-parse", "main"]), head);
    assert_eq!(git_in(&f.remote, &["rev-parse", "refs/heads/main"]), m);
    refused(&publish, "the line moved since this candidate was composed");
    f.exits(2, &["publish", "--release", "9.9-arf-1"]);
}

#[test]
fn arguments_and_configuration_errors_exit_2() {
    let f = Fixture::new();
    for args in [
        &["frobnicate"][..],
        &["status", "--tag", "1.0"],
        &["candidate"],
        &["adopt", "--tag", "1.0"],
        &["verify", "--all", "--release", "x"],
        &["candidate", "--tag", "1.0", "--date", "soon"],
    ] {
        f.exits(2, args);
    }
    f.ok(&["--help"]);
    let run = f.arf_in(&f.upstream, &["status"]);
    assert_eq!(run.code, 2, "{}", run.err);
    f.git(&["checkout", "-q", "main"]);
    let config = f.config().replace("[lines]", "[lines]\nmian = \"x\"");
    commit(&f.fork, &[("arf/fork.toml", &config)], "A typing mistake");
    f.git(&["push", "-q", "origin", "main"]);
    let run = f.exits(2, &["status"]);
    assert!(run.err.contains("mian"), "{}", run.err);
}

#[test]
fn publish_carries_the_upstream_tag() {
    let f = Fixture::new();
    f.adopt();
    let tag = |dir: &std::path::Path, name: &str| {
        git_in(dir, &["rev-parse", &format!("refs/tags/{name}")])
    };
    let upstreams = |name: &str| f.git(&["rev-parse", &format!("refs/arf/upstream/{name}")]);
    assert!(!f.remote_refs().contains("refs/tags/1.0 "));
    f.publish("1.0-arf-1");
    assert_eq!(tag(&f.remote, "1.0"), upstreams("1.0"));
    // An annotated tag arrives as the tag object it is.
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    f.release("1.1");
    assert_eq!(tag(&f.remote, "1.1"), upstreams("1.1"));
    assert_eq!(
        git_in(&f.remote, &["cat-file", "-t", "refs/tags/1.1"]),
        "tag"
    );
    // A second build finds the tag there, here as a lightweight one on the same commit.
    git_in(
        &f.remote,
        &["update-ref", "refs/tags/1.1", "refs/tags/1.1^{commit}"],
    );
    f.release("1.1");
    assert_eq!(
        git_in(&f.remote, &["cat-file", "-t", "refs/tags/1.1"]),
        "commit"
    );
}

#[test]
fn a_differing_upstream_tag_on_the_remote_refuses_the_push() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    f.candidate("1.1");
    let elsewhere = git_in(&f.remote, &["rev-parse", "refs/tags/1.0"]);
    git_in(&f.remote, &["update-ref", "refs/tags/1.1", &elsewhere]);
    let before = f.remote_refs();
    for extra in [&[][..], &["--dry-run"]] {
        let mut args = vec!["publish", "--release", "1.1-arf-1"];
        args.extend_from_slice(extra);
        let run = f.exits(7, &args);
        assert!(run.err.contains("tag 1.1 "), "{}", run.err);
        assert_eq!(f.remote_refs(), before);
    }
}

/// Exit 7: the line is elsewhere, compose again. Exit 6: the candidate is wrong in itself.
#[test]
fn publish_tells_a_moved_line_from_a_wrong_candidate() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    let report = f.candidate("1.1");
    let m = text(&report["commit"]).to_string();
    let head = text(&report["head"]).to_string();
    let publish = ["publish", "--release", "1.1-arf-1"];
    let tree = f.git(&["rev-parse", &format!("{head}^{{tree}}")]);
    let at = |commit: &str| git_in(&f.remote, &["update-ref", "refs/heads/main", commit]);
    let moved = |expected: &str| {
        let before = f.remote_refs();
        let run = f.exits(7, &publish);
        for part in [
            "the line moved since this candidate was composed",
            &head,
            expected,
        ] {
            assert!(run.err.contains(part), "{part}: {}", run.err);
        }
        assert_eq!(f.remote_refs(), before);
    };

    let forward = git_in(&f.remote, &["commit-tree", "-p", &head, "-m", "on", &tree]);
    at(&forward);
    moved(&forward);
    let back = git_in(&f.remote, &["rev-parse", &format!("{head}^1")]);
    at(&back);
    moved(&back);
    git_in(&f.remote, &["update-ref", "-d", "refs/heads/main"]);
    moved("gone");
    at(&head);

    // The line is where it was; the candidate is not what it has to be.
    let series = f.git(&["rev-parse", &format!("{m}^2")]);
    for wrong in [
        f.git(&["commit-tree", "-p", &head, "-p", &series, "-m", "x", &tree]),
        f.git(&["commit-tree", "-p", &head, "-m", "x", &tree]),
        f.git(&["commit-tree", "-m", "x", &tree]),
    ] {
        f.git(&["update-ref", "refs/arf/candidates/1.1-arf-1", &wrong]);
        f.exits(6, &publish);
    }
    f.git(&["update-ref", "refs/arf/candidates/1.1-arf-1", &m]);
    f.ok(&publish);
}

/// What `plan --json` offers, as tags.
fn offered(f: &Fixture, args: &[&str]) -> Vec<String> {
    let run = f.ok(args);
    let plan: serde_json::Value = serde_json::from_str(&run.out).unwrap();
    let plan = plan.as_array().unwrap();
    plan.iter().map(|a| text(&a["tag"]).to_string()).collect()
}

/// Once `next` has released a tag, older ones are behind it: offering them would have a caller
/// try them for ever.
#[test]
fn a_tag_older_than_what_next_released_is_passed_over() {
    let f = Fixture::adopted();
    f.upstream_has("main", "2.0", &[("src/b.txt", "two\n")]);
    f.upstream_has("main", "2.1", &[("src/b.txt", "two one\n")]);
    assert_eq!(offered(&f, &["plan", "--json"]), ["2.1"]);
    f.release("2.1");

    assert_eq!(offered(&f, &["plan", "--json"]), [""; 0]);
    assert_eq!(offered(&f, &["plan", "--all", "--json"]), [""; 0]);
    let run = f.exits(4, &["status"]);
    assert!(run.out.contains("passed over: 2.0\n"), "{}", run.out);
    assert!(!run.out.contains("new 2.0"), "{}", run.out);
    let status = f.exits(4, &["status", "--json"]);
    let status: serde_json::Value = serde_json::from_str(&status.out).unwrap();
    let old = status["tags"].as_array().unwrap();
    let old = old.iter().find(|t| t["tag"] == "2.0").unwrap();
    assert_eq!(old["passed_over"], true, "{old}");
    assert_eq!(old["new"], false, "{old}");

    f.exits(4, &["candidate", "--tag", "2.0"]);
    let run = f.exits(4, &["candidate", "--tag", "2.0", "--line", "next"]);
    assert!(run.err.contains("older than"), "{}", run.err);

    // A new build of an older release on next brings nothing back.
    f.upstream_has("main", "2.3", &[("src/b.txt", "two three\n")]);
    f.release("2.3");
    f.release("2.1");
    f.upstream_has("main", "2.2", &[("src/b.txt", "two two\n")]);
    assert_eq!(offered(&f, &["plan", "--json"]), [""; 0]);
}

/// A backlog is taken oldest first, and then nothing is left behind.
#[test]
fn a_backlog_published_in_order_is_released_whole() {
    let f = Fixture::adopted();
    f.upstream_has("main", "2.0", &[("src/b.txt", "two\n")]);
    f.upstream_has("main", "2.1", &[("src/b.txt", "two one\n")]);
    let tags = offered(&f, &["plan", "--all", "--json"]);
    assert_eq!(tags, ["2.0", "2.1"]);
    for tag in &tags {
        f.release(tag);
    }
    assert_eq!(offered(&f, &["plan", "--all", "--json"]), [""; 0]);
    let run = f.exits(4, &["status"]);
    assert!(!run.out.contains("passed over"), "{}", run.out);
}

/// Moving `main` to a new series goes by what `main` ships, however far `next` has gone.
#[test]
fn main_takes_a_new_series_older_than_what_next_released() {
    let f = Fixture::adopted();
    f.upstream_has("main", "2.1", &[("src/b.txt", "two one\n")]);
    f.report(&["candidate", "--tag", "2.1", "--line", "main"]);
    f.publish("2.1-arf-1");
    f.upstream_has("main", "3.alpha", &[("src/b.txt", "alpha\n")]);
    f.upstream_has("main", "3.beta", &[("src/b.txt", "beta\n")]);
    f.release("3.beta");
    f.exits(4, &["candidate", "--tag", "3.alpha"]);
    f.exits(4, &["candidate", "--tag", "3.alpha", "--line", "next"]);
    let report = f
        .report(&["candidate", "--tag", "3.alpha", "--line", "main"])
        .1;
    assert!(report["commit"].is_string(), "{report:#}");
    f.ok(&["verify", "--candidate", "3.alpha-arf-1"]);
    f.publish("3.alpha-arf-1");
}
