//! The committer of every series commit is the fork.

use crate::fixture::{git_in, text, Fixture, DATE};
use std::process::Command;

const FOREIGN: &str = "Someone Else <else@example.org>";

/// Two patches on `tag` on the branch `branch`, the second with a foreign committer.
fn foreign_series(f: &Fixture, branch: &str, tag: &str) {
    f.git(&[
        "checkout",
        "-q",
        "-B",
        branch,
        &format!("arf/upstream/{tag}"),
    ]);
    std::fs::write(f.fork.join("patch.txt"), "ours\n").unwrap();
    f.git(&["add", "-A"]);
    f.git(&["commit", "-q", "-m", "Add our file\n\nWhy we do it."]);
    std::fs::write(f.fork.join("other.txt"), "theirs\n").unwrap();
    f.git(&["add", "-A"]);
    foreign_commit(&f.fork, &["-m", "Add another file"]);
    f.git(&["checkout", "-q", "--detach", "main"]);
}

fn foreign_commit(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .arg("commit")
        .arg("-q")
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Fixture Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.org")
        .env("GIT_AUTHOR_DATE", "@1600000000 +0200")
        .env("GIT_COMMITTER_DATE", "@1600000000 +0000")
        .env("GIT_COMMITTER_NAME", "Someone Else")
        .env("GIT_COMMITTER_EMAIL", "else@example.org")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn trees(f: &Fixture, range: &str) -> String {
    f.git(&[
        "log",
        "--reverse",
        "--format=%T %an %ae %ad %B",
        "--date=raw",
        range,
    ])
}

#[test]
fn a_foreign_committer_is_refused() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    foreign_series(&f, "foreign", "1.1");
    let second = f.git(&["rev-parse", "foreign"]);
    let (code, report) = f.report(&["candidate", "--tag", "1.1", "--series", "foreign"]);
    assert_eq!(code, 2, "{report:#}");
    assert_eq!(report["failure"]["kind"], "foreign-committer");
    let message = text(&report["failure"]["message"]);
    for part in [second.as_str(), FOREIGN, "--recommit"] {
        assert!(message.contains(part), "{message}");
    }
    assert!(report["commit"].is_null());
    assert_eq!(
        f.git(&["for-each-ref", "refs/arf/candidates"])
            .lines()
            .count(),
        1
    );

    let f = Fixture::new();
    foreign_series(&f, "foreign", "1.0");
    let (code, report) = f.report(&[
        "adopt", "--tag", "1.0", "--series", "foreign", "--line", "main",
    ]);
    assert_eq!(code, 2, "{report:#}");
    assert_eq!(report["failure"]["kind"], "foreign-committer");
    // Only a series that was handed in can be re-created.
    f.exits(2, &["candidate", "--tag", "1.0", "--recommit"]);
}

#[test]
fn recommit_keeps_everything_but_the_committer_and_is_repeatable() {
    for adopting in [false, true] {
        let f = if adopting {
            Fixture::new()
        } else {
            Fixture::adopted()
        };
        let tag = if adopting { "1.0" } else { "1.1" };
        if !adopting {
            f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
        }
        foreign_series(&f, "foreign", tag);
        let mut args = vec![
            if adopting { "adopt" } else { "candidate" },
            "--tag",
            tag,
            "--series",
            "foreign",
            "--recommit",
            "--date",
            DATE,
        ];
        if adopting {
            args.extend(["--line", "main"]);
        }
        let (code, report) = f.report(&args);
        assert_eq!(code, 0, "{report:#}");
        let head = text(&report["series"]).to_string();
        assert_ne!(head, f.git(&["rev-parse", "foreign"]));
        assert_eq!(
            trees(&f, &format!("arf/upstream/{tag}..{head}")),
            trees(&f, &format!("arf/upstream/{tag}..foreign"))
        );
        assert_eq!(
            f.git(&[
                "log",
                "--format=%cn <%ce> %ct %at",
                &format!("arf/upstream/{tag}..{head}")
            ]),
            "Fork Identity <fork@example.org> 1600000000 1600000000\n\
             Fork Identity <fork@example.org> 1600000000 1600000000"
        );
        let listed = report["recommitted"].as_array().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[1]["old"], f.git(&["rev-parse", "foreign"]).as_str());
        assert_eq!(listed[1]["new"], head.as_str());
        assert_eq!(report["commits"][1]["new"], head.as_str());

        let (_, again) = f.report(&args);
        assert_eq!(again["series"], report["series"]);
        assert_eq!(again["recommitted"], report["recommitted"]);
        assert_eq!(again["commit"], report["commit"]);
        f.ok(&["verify", "--candidate", &format!("{tag}-arf-1")]);

        // What is right already is taken unchanged.
        f.git(&["branch", "-f", "right", &head]);
        args[4] = "right";
        let (_, kept) = f.report(&args);
        assert_eq!(kept["series"], head.as_str());
        assert_eq!(kept["recommitted"], serde_json::json!([]));
    }
}

#[test]
fn verify_catches_a_published_release_with_a_foreign_committer() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    let report = f.candidate("1.1");
    let (m, head, series) = (
        text(&report["commit"]).to_string(),
        text(&report["head"]).to_string(),
        text(&report["series"]).to_string(),
    );
    let tree = f.git(&["rev-parse", &format!("{m}^{{tree}}")]);

    // The same release over a series that someone else committed, as an older program would
    // have published it.
    f.git(&["checkout", "-q", "--detach", &series]);
    foreign_commit(&f.fork, &["--amend", "--no-edit"]);
    let foreign = f.git(&["rev-parse", "HEAD"]);
    f.git(&["checkout", "-q", "--detach", "main"]);
    let bad = f.forge(&m, &tree, &[&head, &foreign]);
    f.git(&["push", "-q", "origin", &format!("{bad}:refs/heads/main")]);
    f.git(&[
        "push",
        "-q",
        "origin",
        &format!("{bad}:refs/tags/1.1-arf-1"),
    ]);
    git_in(&f.remote, &["rev-parse", "refs/tags/1.1-arf-1"]);
    for args in [
        &["verify", "--release", "1.1-arf-1"][..],
        &["verify", "--all"],
    ] {
        let run = f.exits(6, args);
        assert!(
            run.err.contains("series-committer: 1.1-arf-1:") && run.err.contains(FOREIGN),
            "{}",
            run.err
        );
    }

    // And a release commit that someone else made, on the line as it was.
    git_in(&f.remote, &["update-ref", "refs/heads/main", &head]);
    f.git(&["checkout", "-q", "--detach", &m]);
    foreign_commit(&f.fork, &["--amend", "--no-edit"]);
    let theirs = f.git(&["rev-parse", "HEAD"]);
    f.git(&["update-ref", "refs/arf/candidates/1.1-arf-1", &theirs]);
    let run = f.exits(6, &["verify", "--candidate", "1.1-arf-1"]);
    assert!(run.err.contains("identity: 1.1-arf-1:"), "{}", run.err);
}
