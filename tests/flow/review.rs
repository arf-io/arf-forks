//! Faults an independent review found, one test each and more.

use crate::fixture::{commit, git_in, numbered, text, Fixture, DATE};

/// Neither name of the agents file is a patch's to write, whichever of them is the fork's on
/// this tag: one would ship and pass for the fork's text next time, the other is upstream's.
#[test]
fn a_series_touches_neither_name_of_the_agents_file() {
    for (upstream, path) in [
        (None, "AGENTS-override.md"),
        (Some("AGENTS.md"), "AGENTS.md"),
    ] {
        let f = Fixture::adopted();
        let files: Vec<(&str, &str)> = upstream.iter().map(|n| (*n, "upstream's\n")).collect();
        f.upstream_has("stable", "1.1", &files);
        f.git(&["checkout", "-q", "-b", "own", "patches"]);
        f.git(&["rebase", "-q", "arf/upstream/1.1"]);
        commit(&f.fork, &[(path, "a patch's\n")], "Write instructions");
        let (code, report) = f.report(&["candidate", "--tag", "1.1", "--series", "own"]);
        assert_eq!(code, 5, "{path}: {report:#}");
        assert_eq!(report["failure"]["kind"], "owned-in-series");
        assert_eq!(report["failure"]["paths"], serde_json::json!([path]));
    }
}

/// What upstream itself does with its `AGENTS.md` is no patch's doing.
#[test]
fn upstream_adds_and_changes_its_agents_file() {
    let f = Fixture::adopted();
    for (tag, theirs) in [("1.1", "upstream's\n"), ("1.2", "upstream's, changed\n")] {
        f.upstream_has("stable", tag, &[("AGENTS.md", theirs)]);
        let report = f.release(tag);
        let m = text(&report["commit"]);
        assert_eq!(f.show(m, "AGENTS.md").as_deref(), Some(theirs));
        assert_eq!(
            f.show(m, "AGENTS-override.md").as_deref(),
            Some(crate::fixture::AGENTS_OURS)
        );
    }
    f.ok(&["verify", "--all"]);
}

const MOVED: &str = "composed against a state that has moved";

fn stale(f: &Fixture, name: &str) {
    let before = f.remote_refs();
    for args in [
        ["verify", "--candidate", name],
        ["publish", "--release", name],
    ] {
        let run = f.exits(7, &args);
        assert!(run.err.contains(MOVED), "{args:?}: {}", run.err);
    }
    assert_eq!(f.remote_refs(), before);
}

/// One tag for each line, both composed before either is published: `next` would be made from
/// main as it was.
#[test]
fn main_published_first_leaves_the_candidate_of_next_behind() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.upstream_has("main", "3.0", &[]);
    f.candidate("1.1");
    f.candidate("3.0");
    f.publish("1.1-arf-1");
    stale(&f, "3.0-arf-1");
    f.release("3.0");
}

/// The other order: main's candidate is still what it was composed as.
#[test]
fn next_published_first_leaves_mains_candidate_good() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.upstream_has("main", "3.0", &[]);
    f.candidate("1.1");
    f.candidate("3.0");
    f.publish("3.0-arf-1");
    f.publish("1.1-arf-1");
}

/// `next` is there and does not move, but main has a newer series than the one the candidate
/// of `next` replayed.
#[test]
fn a_newer_series_on_main_leaves_the_candidate_of_next_behind() {
    let f = Fixture::adopted();
    f.upstream_has("main", "3.0", &[]);
    f.release("3.0");
    f.upstream_has("stable", "4.0", &[("VERSION", "4.0\n")]);
    f.upstream_has("main", "5.0", &[]);
    f.ok(&["candidate", "--tag", "5.0", "--line", "next"]);
    f.ok(&["candidate", "--tag", "4.0", "--line", "main"]);
    f.publish("4.0-arf-1");
    stale(&f, "5.0-arf-1");
    let report = f.candidate("5.0");
    assert_eq!(report["previous"], "4.0-arf-1", "{report:#}");
    f.publish("5.0-arf-1");
}

/// The candidate ref is read once: what is verified is what is pushed, whatever the ref says
/// a moment later.
#[test]
fn a_candidate_that_changes_under_publish_is_not_pushed_unverified() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    let report = f.candidate("1.1");
    let good = text(&report["commit"]).to_string();
    let parents = [text(&report["head"]), text(&report["series"])];
    let tree = f.altered_tree(&good, &[("src/b.txt", Some("sneaked in\n"))]);
    let bad = f.forge(&good, &tree, &parents);
    let name = "refs/arf/candidates/1.1-arf-1";
    f.git(&["update-ref", name, &bad]);
    // After the first look at the ref, a good candidate takes its place.
    let script = format!(
        "case \"$*\" in *{name}*) if [ ! -e \"$once\" ]; then : > \"$once\"; \
         \"$real\" \"$@\"; s=$?; \"$real\" -C '{}' update-ref {name} {good}; exit $s; fi;; esac",
        f.fork.display()
    );
    let before = f.remote_refs();
    let run = f.arf_shim(&script, &["publish", "--release", "1.1-arf-1"]);
    assert_eq!(run.code, 6, "{}{}", run.out, run.err);
    assert_eq!(f.remote_refs(), before);
}

/// Likewise upstream's tag: the object that was looked at is the one that is pushed.
#[test]
fn an_upstream_tag_that_changes_under_publish_is_pushed_as_it_was_seen() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.candidate("1.1");
    let tag = f.git(&["rev-parse", "refs/arf/upstream/1.1"]);
    let script = format!(
        "case \" $* \" in *\" push \"*) \"$real\" -C '{}' update-ref refs/arf/upstream/1.1 \
         refs/arf/upstream/1.0;; esac",
        f.fork.display()
    );
    let run = f.arf_shim(&script, &["publish", "--release", "1.1-arf-1"]);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert_eq!(git_in(&f.remote, &["rev-parse", "refs/tags/1.1"]), tag);
}

/// Between the look at the remote and the push somebody takes a commit off the line, or the
/// line itself. The push must not put it back.
#[test]
fn a_line_withdrawn_under_publish_is_not_pushed_back() {
    for withdraw in [
        "update-ref refs/heads/main refs/heads/main^1",
        "update-ref -d refs/heads/main",
    ] {
        let f = Fixture::adopted();
        f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
        f.candidate("1.1");
        let script = format!(
            "case \" $* \" in *\" push \"*) \"$real\" -C '{}' {withdraw};; esac",
            f.remote.display()
        );
        let run = f.arf_shim(&script, &["publish", "--release", "1.1-arf-1"]);
        assert_eq!(run.code, 7, "{withdraw}: {}{}", run.out, run.err);
        assert!(
            run.err.contains("the push was refused"),
            "{withdraw}: {}",
            run.err
        );
        let refs = f.remote_refs();
        assert!(!format!("{refs:?}").contains("1.1-arf-1"), "{refs:?}");
        let heads = git_in(&f.remote, &["for-each-ref", "refs/heads/main"]);
        assert!(withdraw.contains("-d") == heads.is_empty(), "{heads}");
    }
}

/// A line that is to be made is made only if it is still not there.
#[test]
fn a_next_line_made_by_someone_else_under_publish_is_not_moved() {
    let f = Fixture::adopted();
    f.upstream_has("main", "3.0", &[]);
    f.candidate("3.0");
    // Theirs is main's head, which ours descends from: a plain push would move it on.
    let script = format!(
        "case \" $* \" in *\" push \"*) \"$real\" -C '{}' update-ref refs/heads/next \
         refs/heads/main;; esac",
        f.remote.display()
    );
    let run = f.arf_shim(&script, &["publish", "--release", "3.0-arf-1"]);
    assert_eq!(run.code, 7, "{}{}", run.out, run.err);
    assert_eq!(
        git_in(&f.remote, &["rev-parse", "refs/heads/next"]),
        git_in(&f.remote, &["rev-parse", "refs/heads/main"])
    );
}

const CANDIDATE: [&str; 5] = ["candidate", "--tag", "1.1", "--date", DATE];

/// Nothing in the work tree, the clone or the person's settings tells the replay how to merge.
#[test]
fn a_union_attribute_does_not_hide_a_conflict() {
    let f = Fixture::adopted();
    f.upstream_has(
        "stable",
        "1.1",
        &[("src/a.txt", &numbered(&[(5, "line five, theirs")]))],
    );
    let conflicts = |env: &[(&str, Option<&str>)], source: &str| {
        let run = f.arf_env(env, &CANDIDATE);
        assert_eq!(run.code, 3, "{source}: {}{}", run.out, run.err);
    };
    conflicts(&[], "nothing");

    let attributes = f.fork.join(".gitattributes");
    std::fs::write(&attributes, "src/a.txt merge=union\n").unwrap();
    conflicts(&[], "work tree");
    std::fs::remove_file(&attributes).unwrap();

    let info = f.fork.join(".git/info/attributes");
    std::fs::create_dir_all(info.parent().unwrap()).unwrap();
    std::fs::write(&info, "src/a.txt merge=union\n").unwrap();
    conflicts(&[], "info/attributes");

    f.git(&["config", "merge.ours.driver", "true"]);
    std::fs::write(&info, "src/a.txt merge=ours\n").unwrap();
    conflicts(&[], "a merge driver");
    std::fs::remove_file(&info).unwrap();

    let global = f.root.join("hostile.gitconfig");
    let theirs = f.root.join("hostile.attributes");
    std::fs::write(&theirs, "src/a.txt merge=union\n").unwrap();
    let text = format!("[core]\n\tattributesFile = {}\n", theirs.display());
    std::fs::write(&global, text).unwrap();
    conflicts(
        &[("GIT_CONFIG_GLOBAL", global.to_str())],
        "the person's attributes",
    );
    let run = f.arf_hostile(&CANDIDATE);
    assert_eq!(run.code, 3, "hostile: {}{}", run.out, run.err);
}

/// What upstream's own tree declares does apply: it is part of the input.
#[test]
fn an_attribute_of_upstreams_tree_applies() {
    let f = Fixture::adopted();
    f.upstream_has(
        "stable",
        "1.1",
        &[
            ("src/a.txt", &numbered(&[(5, "line five, theirs")])),
            (".gitattributes", "src/a.txt merge=union\n"),
        ],
    );
    let report = f.candidate("1.1");
    let merged = f
        .show(text(&report["commit"]), "src/a.txt")
        .unwrap_or_default();
    assert!(
        merged.contains("theirs") && merged.contains("ours"),
        "{merged}"
    );
}

/// The person's rename settings do not decide what a release is.
#[test]
fn rename_settings_do_not_change_the_release() {
    let f = Fixture::adopted();
    git_in(&f.upstream, &["checkout", "-q", "stable"]);
    git_in(&f.upstream, &["mv", "src/a.txt", "src/moved.txt"]);
    f.upstream_has("stable", "1.1", &[]);
    let id = || f.git(&["rev-parse", "refs/arf/candidates/1.1-arf-1"]);
    f.ok(&CANDIDATE);
    let plain = id();
    let global = f.root.join("hostile.gitconfig");
    let settings = "[merge]\n\trenames = false\n\tdirectoryRenames = false\n\tconflictStyle = diff3\n\trenameLimit = 1\n[diff]\n\trenameLimit = 1\n\trenames = false\n";
    std::fs::write(&global, settings).unwrap();
    let run = f.arf_env(&[("GIT_CONFIG_GLOBAL", global.to_str())], &CANDIDATE);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert_eq!(id(), plain);
    let run = f.arf_hostile(&CANDIDATE);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert_eq!(id(), plain);
    f.git(&["config", "merge.renames", "false"]);
    f.ok(&CANDIDATE);
    assert_eq!(id(), plain);
}

/// Refs are bytes. One that is not UTF-8 cannot be asked for by name, so it is passed over.
#[test]
fn a_tag_name_that_is_not_utf8_blocks_nothing() {
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::adopted();
    let name = std::ffi::OsStr::from_bytes(b"9.9\xff-arf-1");
    let head = git_in(&f.remote, &["rev-parse", "refs/heads/main"]);
    std::fs::write(f.remote.join("refs/tags").join(name), format!("{head}\n")).unwrap();
    let theirs = git_in(&f.upstream, &["rev-parse", "1.0"]);
    let tags = f.upstream.join(".git/refs/tags");
    std::fs::write(tags.join(name), format!("{theirs}\n")).unwrap();

    let run = f.exits(4, &["status"]);
    let warning = "warning: skipped a tag whose name is not UTF-8";
    assert!(run.err.contains(warning), "{}", run.err);
    let run = f.ok(&["fetch-upstream"]);
    assert!(run.err.contains(warning), "{}{}", run.out, run.err);
}

/// Nothing the program starts may wait for a person, whatever the environment offers.
#[test]
fn no_git_call_may_ask_for_anything() {
    let f = Fixture::adopted();
    f.upstream_release("stable", "1.1", &[("VERSION", "1.1\n")]);
    let log = f.root.join("asked");
    let script = format!(
        "printf '%s|%s|%s\\n' \"${{GIT_TERMINAL_PROMPT-unset}}\" \"${{GIT_ASKPASS-unset}}\" \
         \"${{SSH_ASKPASS-unset}}\" >> '{}'",
        log.display()
    );
    let env = [
        ("GIT_ASKPASS", Some("/bin/false")),
        ("SSH_ASKPASS", Some("/bin/false")),
    ];
    for args in [&["fetch-upstream"][..], &["candidate", "--tag", "1.1"]] {
        let run = f.arf_shim_env(&script, &env, args);
        assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    }
    let seen = std::fs::read_to_string(&log).unwrap();
    assert!(seen.lines().all(|l| l == "0||unset"), "{seen}");
}

/// A transfer that does not end is ended, with everything it started.
#[test]
fn a_network_call_has_a_deadline() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.candidate("1.1");
    let before = f.remote_refs();
    let upstream = f.upstream.display().to_string();
    for (stalls, args, code) in [
        (
            "*\" push \"*",
            &["publish", "--release", "1.1-arf-1"][..],
            7,
        ),
        ("*\" ls-remote \"*", &["status"], 7),
        ("*\" fetch \"*", &["status"], 7),
        ("*", &["fetch-upstream"], 2),
    ] {
        // Upstream's case stalls at the calls that name upstream, and at no other.
        let pattern = if code == 2 {
            format!("*'{upstream}'*")
        } else {
            stalls.to_string()
        };
        let survived = f.root.join("survived");
        let script = format!(
            "case \" $* \" in {pattern}) sh -c \"sleep 4; : > '{}'\"; exit 0;; esac",
            survived.display()
        );
        let run = f.arf_shim_env(&script, &[("ARF_FORKS_NET_TIMEOUT", Some("1"))], args);
        assert_eq!(run.code, code, "{args:?}: {}{}", run.out, run.err);
        assert!(run.err.contains("deadline of 1 s"), "{args:?}: {}", run.err);
        std::thread::sleep(std::time::Duration::from_secs(4));
        assert!(
            !survived.exists(),
            "{args:?}: what git started was left running"
        );
    }
    assert_eq!(f.remote_refs(), before);
    let run = f.arf_env(&[("ARF_FORKS_NET_TIMEOUT", Some("soon"))], &["status"]);
    assert_eq!(run.code, 2, "{}{}", run.out, run.err);
}

/// The push goes unsigned whatever the settings say, and the hooks of the place it runs in stay
/// in force.
#[test]
fn a_push_is_unsigned_and_its_hooks_are_heard() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.candidate("1.1");
    f.git(&["config", "push.gpgSign", "true"]);
    let hook = f.fork.join(".git/hooks/pre-push");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho 'the policy says no'\nexit 1\n").unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&hook, mode).unwrap();
    let before = f.remote_refs();
    let run = f.exits(7, &["publish", "--release", "1.1-arf-1"]);
    assert!(run.err.contains("the policy says no"), "{}", run.err);
    assert_eq!(f.remote_refs(), before);
    std::fs::remove_file(&hook).unwrap();
    f.publish("1.1-arf-1");
}

/// Two runs in one repository take turns: the one could delete what the other just recorded.
#[test]
fn a_second_run_waits_its_turn() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    f.candidate("1.1");

    // Held for the whole of a command that writes, the push included.
    let log = f.root.join("second");
    let script = format!(
        "case \" $* \" in *\" push \"*) ARF_FORKS_LOCK_WAIT=0 '{}' -C '{}' status > '{log}' 2>&1; \
         echo \"exit $?\" >> '{log}';; esac",
        env!("CARGO_BIN_EXE_arf-forks"),
        f.fork.display(),
        log = log.display()
    );
    let run = f.arf_shim(&script, &["publish", "--release", "1.1-arf-1"]);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    let second = std::fs::read_to_string(&log).unwrap();
    assert!(second.contains("another arf-forks (pid "), "{second}");
    assert!(second.ends_with("exit 1\n"), "{second}");

    let path = f.fork.join(".git/arf-forks.lock");
    let held = std::fs::File::options().write(true).open(&path).unwrap();
    held.lock().unwrap();
    let env = [("ARF_FORKS_LOCK_WAIT", Some("1"))];
    let run = f.arf_env(&env, &["status"]);
    assert_eq!(run.code, 1, "{}{}", run.out, run.err);
    // What writes nothing waits for nobody.
    let run = f.arf_env(&env, &["--no-sync", "status"]);
    assert_eq!(run.code, 4, "{}{}", run.out, run.err);
    // And what waits goes on when its turn comes.
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(1));
        drop(held);
    });
    f.exits(4, &["status"]);
    release.join().unwrap();
}

/// What a killed run left behind goes; what a running one holds stays.
#[test]
fn files_of_dead_runs_are_removed() {
    let f = Fixture::adopted();
    let git = f.fork.join(".git");
    let dead = ["arf-index.999999999.0", "arf-index.999999999.1.lock"];
    let live = format!("arf-index.{}.0", std::process::id());
    for name in dead.iter().chain([&live.as_str()]) {
        std::fs::write(git.join(name), "").unwrap();
    }
    std::fs::create_dir_all(git.join("arf-replay.999999999.0/refs")).unwrap();
    f.exits(4, &["status"]);
    for name in dead.iter().chain(["arf-replay.999999999.0"].iter()) {
        assert!(!git.join(name).exists(), "{name} is still there");
    }
    assert!(git.join(live).exists());
}

/// With a remote, the settings are what its `main` holds or what the caller names, and never
/// whatever happens to be checked out or branched here.
#[test]
fn settings_never_come_from_what_is_checked_out() {
    let f = Fixture::new();
    git_in(&f.remote, &["update-ref", "-d", "refs/heads/main"]);
    // HEAD and the local `main` both have settings; neither is asked.
    let run = f.exits(2, &["status"]);
    assert!(run.err.contains("--config-from"), "{}", run.err);

    // A fork's first release, before its `main` is on the remote: `adopt` reads the settings of
    // the line it is told, and `publish` is told where they are.
    let from = ["--config-from", "main"];
    f.adopt();
    f.exits(2, &["publish", "--release", "1.0-arf-1"]);
    f.ok(&[from[0], from[1], "publish", "--release", "1.0-arf-1"]);
    // From then on the remote says.
    f.exits(4, &["status"]);

    // Without a remote there is nothing to prefer.
    f.git(&["remote", "remove", "origin"]);
    f.git(&["checkout", "-q", "--detach", "main"]);
    let run = f.arf(&["--no-sync", "status"]);
    assert!(!run.err.contains("--config-from"), "{}", run.err);
}

/// A whole release by a person with a hostile configuration is the release anybody makes.
#[test]
fn a_hostile_user_configuration_changes_nothing() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    let clean = text(&f.candidate("1.1")["commit"]).to_string();
    for args in [
        &["fetch-upstream"][..],
        &["candidate", "--tag", "1.1", "--date", DATE],
        &["verify", "--candidate", "1.1-arf-1"],
        &["publish", "--release", "1.1-arf-1"],
        &["verify", "--all"],
    ] {
        let run = f.arf_hostile(args);
        assert_eq!(run.code, 0, "{args:?}: {}{}", run.out, run.err);
    }
    assert_eq!(git_in(&f.remote, &["rev-parse", "refs/heads/main"]), clean);
    assert_eq!(f.arf_hostile(&["status"]).code, 4);
}

/// The invariant that no other test breaks: upstream has a file where the fork's stand.
#[test]
fn verify_names_an_owned_path_that_upstream_has_too() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("arf/theirs", "upstream's\n")]);
    let line = git_in(&f.remote, &["rev-parse", "refs/heads/main"]);
    f.git(&["checkout", "-q", "-b", "own", "patches"]);
    f.git(&["rebase", "-q", "arf/upstream/1.1"]);
    let message = f
        .git(&["log", "-1", "--format=%B", &line])
        .replace("1.0", "1.1");
    let message = message.replace("Previous: none", "Previous: 1.0-arf-1");
    let tree = f.git(&["rev-parse", "own^{tree}"]);
    let forged = f.git(&[
        "commit-tree",
        "-p",
        &line,
        "-p",
        "own",
        "-m",
        &message,
        &tree,
    ]);
    f.git(&["update-ref", "refs/arf/candidates/1.1-arf-1", &forged]);
    let run = f.exits(6, &["verify", "--candidate", "1.1-arf-1"]);
    assert!(run.err.contains("collision: 1.1-arf-1:"), "{}", run.err);
    assert!(run.err.contains("arf/theirs"), "{}", run.err);
}

/// History that is cut short would make releases into strays, so it is refused.
#[test]
fn a_shallow_repository_is_refused_unless_nothing_needed_is_cut() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    f.release("1.1");
    let shallow = f.root.join("shallow");
    let url = format!("file://{}", f.remote.display());
    git_in(&f.root, &["clone", "-q", "--depth", "1", &url, "shallow"]);
    let run = f.arf_in(&shallow, &["status"]);
    assert_eq!(run.code, 2, "{}{}", run.out, run.err);
    assert!(run.err.contains("shallow"), "{}", run.err);
    assert!(run.err.contains("--unshallow"), "{}", run.err);
    git_in(&shallow, &["fetch", "-q", "--unshallow"]);
    assert_eq!(f.arf_in(&shallow, &["fetch-upstream"]).code, 0);
    let run = f.arf_in(&shallow, &["status"]);
    assert_eq!(run.code, 4, "{}{}", run.out, run.err);

    // A branch that the program does not read may be cut where it likes.
    git_in(&f.upstream, &["checkout", "-q", "--orphan", "apart"]);
    commit(&f.upstream, &[("a", "1\n")], "One");
    commit(&f.upstream, &[("a", "2\n")], "Two");
    let url = format!("file://{}", f.upstream.display());
    f.git(&[
        "fetch",
        "-q",
        "--no-tags",
        "--depth",
        "1",
        &url,
        "apart:refs/heads/apart",
    ]);
    assert_eq!(f.git(&["rev-parse", "--is-shallow-repository"]), "true");
    f.exits(4, &["status"]);
}

/// Where the refs are kept makes no difference.
#[test]
fn packed_refs_are_read_like_any_others() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    f.candidate("1.1");
    for repository in [&f.fork, &f.remote] {
        git_in(repository, &["pack-refs", "--all", "--prune"]);
    }
    f.publish("1.1-arf-1");
    git_in(&f.fork, &["pack-refs", "--all", "--prune"]);
    f.exits(4, &["status"]);
    f.ok(&["verify", "--all"]);
}

/// Upstream's tags are lightweight, annotated or a tag of a tag; each leads to its commit, and
/// only another commit is a move.
#[test]
fn a_tag_of_a_tag_leads_to_its_commit() {
    let f = Fixture::adopted();
    f.upstream_release("stable", "1.2", &[("VERSION", "1.2\n")]);
    let id = git_in(&f.upstream, &["rev-parse", "1.2"]);
    let wrap = |name: &str, over: &str| {
        git_in(&f.upstream, &["tag", "-f", "-a", "-m", name, name, over]);
    };
    wrap("inner", &id);
    wrap("1.2", "inner");
    f.ok(&["fetch-upstream"]);
    let report = f.release("1.2");
    assert_eq!(text(&report["upstream"]), id);
    f.ok(&["verify", "--all"]);

    // Made anew over another object, on the same commit.
    wrap("other", &id);
    wrap("1.2", "other");
    f.ok(&["fetch-upstream"]);
    let next = commit(&f.upstream, &[("VERSION", "1.2+\n")], "More");
    wrap("third", &next);
    wrap("1.2", "third");
    let run = f.exits(2, &["fetch-upstream"]);
    assert!(run.err.contains("upstream-tag-moved"), "{}", run.err);
    assert!(run.err.contains(&next), "{}", run.err);
}

/// A local branch named like a line is not that line while there is a remote to ask: neither its
/// settings nor its files get into a release.
#[test]
fn a_local_branch_is_not_the_line_the_remote_lacks() {
    let f = Fixture::adopted();
    f.git(&["checkout", "-q", "-B", "next", "main"]);
    let other = f.config().replace("Fork Identity", "Somebody Else");
    let local = commit(&f.fork, &[("arf/fork.toml", other.as_str())], "Mine");
    f.git(&["checkout", "-q", "--detach"]);
    f.upstream_has("main", "3.0", &[]);
    let run = f.exits(
        2,
        &[
            "adopt", "--tag", "3.0", "--series", "patches", "--line", "next",
        ],
    );
    assert!(
        run.err.contains("line next is not on origin"),
        "{}",
        run.err
    );
    let report = f.candidate("3.0");
    assert_eq!(report["line"], "next");
    assert_ne!(text(&report["head"]), local);
    f.publish("3.0-arf-1");
}
