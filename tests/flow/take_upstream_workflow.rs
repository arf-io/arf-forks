//! `fork/arf-take-upstream.yml` is the workflow every fork runs to take a new upstream tag. Its
//! shell steps are run here as they stand in the file, each job in a clone of its own as on
//! GitHub, against the fixture's repositories. What only GitHub can run (the container, the
//! actions, a push that signs in) is held to its form.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::fixture::{git_in, numbered, Fixture};
use super::release_workflow::{code, job};

const REPLAY: &str = "Replay the patches and compose the release";
const AGAIN: &str = "Make the release commit again";

fn text() -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("fork/arf-take-upstream.yml");
    std::fs::read_to_string(file).unwrap()
}

/// The lines of one step of a job, without the line that names it.
fn step(text: &str, of: &str, name: &str) -> Vec<String> {
    let lines = job(text, of);
    let head = format!("      - name: {name}");
    let from = lines
        .iter()
        .position(|l| *l == head)
        .unwrap_or_else(|| panic!("no step `{name}` in the job {of}"));
    lines[from + 1..]
        .iter()
        .take_while(|l| !l.starts_with("      - ") && !l.starts_with("      #"))
        .cloned()
        .collect()
}

/// The script of a step, as bash is given it.
fn script(text: &str, of: &str, name: &str) -> String {
    let lines = step(text, of, name);
    let at = lines
        .iter()
        .position(|l| l.starts_with("        run:"))
        .unwrap_or_else(|| panic!("the step `{name}` runs no script"));
    let first = lines[at]["        run:".len()..].trim();
    if first != "|" {
        return format!("{first}\n");
    }
    let whole: String = lines[at + 1..]
        .iter()
        .map(|l| format!("{}\n", l.strip_prefix("          ").unwrap_or("")))
        .collect();
    // The empty line between two steps is not the script's.
    format!("{}\n", whole.trim_end())
}

/// What one job on GitHub has: a clone of the fork of its own and a folder for its files.
struct Job {
    work: PathBuf,
    temp: PathBuf,
    path: String,
}

fn start(f: &Fixture, name: &str) -> Job {
    let at = f.root.join(name);
    let (work, temp, bin) = (at.join("work"), at.join("temp"), f.root.join("bin"));
    std::fs::create_dir_all(&temp).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let program = bin.join("arf-forks");
    if !program.exists() {
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_arf-forks"), &program).unwrap();
    }
    git_in(
        &f.root,
        &[
            "clone",
            "-q",
            f.remote.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    Job { work, temp, path }
}

struct Ran {
    code: i32,
    said: String,
    outputs: BTreeMap<String, String>,
    env: String,
}

impl Job {
    /// Run a step's script as the runner does. Nothing says who commits: the program has to
    /// know that from the fork's settings, and the three jobs must still agree.
    fn run(&self, script: &str, env: &[(&str, &str)]) -> Ran {
        let file = self.temp.join("step.sh");
        let (outputs, kept) = (self.temp.join("outputs.txt"), self.temp.join("env.txt"));
        std::fs::write(&file, script).unwrap();
        std::fs::write(&outputs, "").unwrap();
        std::fs::write(&kept, "").unwrap();
        let mut command = Command::new("bash");
        command
            .args(["--noprofile", "--norc", "-eo", "pipefail"])
            .arg(&file)
            .current_dir(&self.work)
            .env("PATH", &self.path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("ARF_FORKS_ALLOW_LOCAL_UPSTREAM", "1")
            .env("RUNNER_TEMP", &self.temp)
            .env("GITHUB_WORKSPACE", &self.work)
            .env("GITHUB_OUTPUT", &outputs)
            .env("GITHUB_ENV", &kept)
            .env("GITHUB_RUN_NUMBER", "1")
            .stdin(Stdio::null());
        for name in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_AUTHOR_DATE",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "GIT_COMMITTER_DATE",
            "ARF_FORKS_UPSTREAM_URL",
        ] {
            command.env_remove(name);
        }
        for (name, value) in env {
            command.env(name, value);
        }
        let out = command.output().expect("bash runs");
        let outputs = std::fs::read_to_string(&outputs)
            .unwrap()
            .lines()
            .map(|l| {
                let (name, value) = l.split_once('=').expect("name=value");
                (name.to_string(), value.to_string())
            })
            .collect();
        Ran {
            code: out.status.code().expect("not killed"),
            said: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            outputs,
            env: std::fs::read_to_string(&kept).unwrap(),
        }
    }

    fn result(&self) -> Value {
        let file = self.temp.join("arf-result/result.json");
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(&self.work, args)
    }
}

/// The first release is published, and upstream has released 1.1 since.
fn with_a_new_tag() -> Fixture {
    let f = Fixture::adopted();
    f.upstream_release("stable", "1.1", &[("VERSION", "1.1\n")]);
    f
}

/// What the job `replay` hands to the two after it.
fn handed_on(ran: &Ran) -> Vec<(&str, &str)> {
    [
        ("TAG", "tag"),
        ("RELEASE", "release"),
        ("COMMIT", "commit"),
        ("DATE", "date"),
    ]
    .into_iter()
    .map(|(name, output)| (name, ran.outputs[output].as_str()))
    .collect()
}

#[test]
fn a_new_tag_goes_through_three_jobs_that_share_four_values_and_is_published() {
    let text = text();
    let f = with_a_new_tag();
    let before = f.remote_refs();

    let replay = start(&f, "replay");
    let ran = replay.run(&script(&text, "replay", REPLAY), &[("ASKED", "")]);
    assert_eq!(ran.code, 0, "{}", ran.said);
    assert_eq!(ran.outputs["tag"], "1.1");
    assert_eq!(ran.outputs["release"], "1.1-arf-1");
    let commit = ran.outputs["commit"].clone();
    assert_eq!(commit.len(), 40, "{commit}");
    assert!(ran.outputs["date"].parse::<u64>().unwrap() > 1_700_000_000);
    assert_eq!(
        ran.outputs.keys().collect::<Vec<_>>(),
        ["commit", "date", "dir", "release", "tag"]
    );
    // The job that builds writes the result of a tag that is handed on.
    assert_eq!(replay.result(), serde_json::json!([]));
    assert_eq!(
        f.remote_refs(),
        before,
        "the job that replays publishes nothing"
    );
    let values = handed_on(&ran);

    let build = start(&f, "build");
    let again = build.run(&script(&text, "build", AGAIN), &values);
    assert_eq!(again.code, 0, "{}", again.said);
    assert_eq!(build.git(&["rev-parse", "HEAD"]), commit);
    let upstream = git_in(&f.upstream, &["rev-parse", "1.1^{commit}"]);
    assert_eq!(again.env, format!("ARF_BASE={upstream}\n"));
    let untouched = "Check that the build left the checkout untouched";
    let clean = build.run(&script(&text, "build", untouched), &[]);
    assert_eq!(clean.code, 0, "{}", clean.said);
    std::fs::write(build.work.join("left-behind"), "").unwrap();
    let dirty = build.run(&script(&text, "build", untouched), &[]);
    assert_ne!(dirty.code, 0, "a file the build left is seen");
    assert!(dirty.said.contains("left-behind"), "{}", dirty.said);
    let mut built = values.clone();
    built.push(("BUILT", "success"));
    let wrote = build.run(&script(&text, "build", "Write the result"), &built);
    assert_eq!(wrote.code, 0, "{}", wrote.said);
    let result = build.result();
    assert_eq!(result[0]["tag"], "1.1");
    assert!(result[0]["step"].is_null(), "{result:#}");
    assert_eq!(result[0]["report"]["release"], "1.1-arf-1");
    assert_eq!(result[0]["report"]["commit"], commit.as_str());
    assert_eq!(
        f.remote_refs(),
        before,
        "the job that builds publishes nothing"
    );

    let publish = start(&f, "publish");
    let again = publish.run(&script(&text, "publish", AGAIN), &values);
    assert_eq!(again.code, 0, "{}", again.said);
    let published = publish.run(&script(&text, "publish", "Publish"), &values);
    assert_eq!(published.code, 0, "{}", published.said);
    let refs = f.remote_refs();
    assert!(
        refs.contains(&format!("refs/heads/main {commit}")),
        "{refs}"
    );
    assert!(
        refs.contains(&format!("refs/tags/1.1-arf-1 {commit}")),
        "{refs}"
    );
    assert!(refs.contains("refs/tags/1.1 "), "{refs}");
    let all = publish.run("arf-forks verify --all\n", &[]);
    assert_eq!(all.code, 0, "{}", all.said);
    // The day after: nothing new, and the same steps say so.
    let next = start(&f, "next-day");
    let ran = next.run(&script(&text, "replay", REPLAY), &[("ASKED", "")]);
    assert_eq!(ran.code, 0, "{}", ran.said);
    assert!(ran.said.contains("nothing new"), "{}", ran.said);
}

#[test]
fn the_runs_take_turns_between_the_lines_that_have_a_new_tag() {
    let text = text();
    let f = with_a_new_tag();
    f.upstream_release("main", "2.rc", &[("VERSION", "2.rc\n")]);
    let replay = script(&text, "replay", REPLAY);
    let taken = |run: &str| {
        let job = start(&f, &format!("run-{run}"));
        let ran = job.run(&replay, &[("ASKED", ""), ("GITHUB_RUN_NUMBER", run)]);
        assert_eq!(ran.code, 0, "{}", ran.said);
        ran.outputs["release"].clone()
    };
    // Nothing is published between these runs, as when the tag of one line keeps failing.
    assert_eq!(taken("7"), "2.rc-arf-1");
    assert_eq!(taken("8"), "1.1-arf-1");
    assert_eq!(taken("9"), "2.rc-arf-1");
}

#[test]
fn what_the_first_job_hands_on_is_written_in_one_place_from_the_report() {
    // Every line of the script that writes an output: the folder of the result, the three values
    // the program has checked, and the date the script itself took.
    let text = text();
    let replay = script(&text, "replay", REPLAY);
    let writes: Vec<&str> = replay
        .lines()
        .map(str::trim)
        .filter(|l| l.contains("GITHUB_OUTPUT"))
        .collect();
    assert_eq!(
        writes,
        [
            r#"echo "dir=$RUNNER_TEMP/arf-result" >> "$GITHUB_OUTPUT""#,
            r#"cat "$RUNNER_TEMP/outputs" >> "$GITHUB_OUTPUT""#,
            r#"echo "date=$date" >> "$GITHUB_OUTPUT""#,
        ]
    );
    // What that file holds comes from the report alone, and only in a plain form.
    let made: Vec<&str> = replay
        .lines()
        .filter(|l| l.contains("$RUNNER_TEMP/outputs"))
        .collect();
    assert_eq!(made.len(), 3, "{made:?}");
    assert!(
        made[0].ends_with(r#""$report" > "$RUNNER_TEMP/outputs""#),
        "{}",
        made[0]
    );
    assert!(replay.contains(r#"select(test("^[a-z]+=[0-9A-Za-z._+-]+$"))"#));
    assert!(replay.contains("date=$(date +%s)\n"));
    assert!(!replay.contains("GITHUB_ENV"));
}

#[test]
fn a_build_that_failed_is_written_as_the_step_that_failed() {
    let text = text();
    let f = with_a_new_tag();
    let ran = start(&f, "replay").run(&script(&text, "replay", REPLAY), &[("ASKED", "")]);
    let build = start(&f, "build");
    assert_eq!(
        build
            .run(&script(&text, "build", AGAIN), &handed_on(&ran))
            .code,
        0
    );
    for (outcome, step) in [("failure", "build"), ("", "replay"), ("skipped", "replay")] {
        let mut values = handed_on(&ran);
        values.push(("BUILT", outcome));
        let wrote = build.run(&script(&text, "build", "Write the result"), &values);
        assert_eq!(wrote.code, 0, "{}", wrote.said);
        assert_eq!(build.result()[0]["step"], step, "{outcome:?}");
    }
    // The build is the fork's own script and nothing else.
    assert_eq!(
        script(&text, "build", "Build and test"),
        "arf/ci/build.sh\n"
    );
}

#[test]
fn a_day_without_a_new_tag_is_a_run_that_hands_nothing_on() {
    let text = text();
    let f = Fixture::adopted();
    let before = f.remote_refs();
    let replay = start(&f, "replay");
    let ran = replay.run(&script(&text, "replay", REPLAY), &[("ASKED", "")]);
    assert_eq!(ran.code, 0, "{}", ran.said);
    assert!(ran.said.contains("nothing new"), "{}", ran.said);
    assert_eq!(ran.outputs.keys().collect::<Vec<_>>(), ["dir"]);
    assert_eq!(replay.result(), serde_json::json!([]));
    assert_eq!(f.remote_refs(), before);
}

#[test]
fn a_conflict_stops_in_the_job_that_replays_and_the_result_names_it() {
    let text = text();
    let f = Fixture::adopted();
    f.upstream_release(
        "stable",
        "1.1",
        &[("src/a.txt", &numbered(&[(5, "line five, theirs")]))],
    );
    let before = f.remote_refs();
    let replay = start(&f, "replay");
    let ran = replay.run(&script(&text, "replay", REPLAY), &[("ASKED", "")]);
    assert_eq!(ran.code, 3, "{}", ran.said);
    assert_eq!(ran.outputs.keys().collect::<Vec<_>>(), ["dir"]);
    let result = replay.result();
    assert_eq!(result[0]["tag"], "1.1");
    assert_eq!(result[0]["step"], "replay");
    assert_eq!(result[0]["report"]["failure"]["kind"], "conflict");
    assert_eq!(
        result[0]["report"]["failure"]["conflict"]["files"],
        serde_json::json!(["src/a.txt"])
    );
    assert_eq!(f.remote_refs(), before);
}

#[test]
fn a_tag_named_by_hand_is_taken_and_one_of_an_older_series_is_nothing_to_do() {
    let text = text();
    let f = with_a_new_tag();
    let asked = start(&f, "asked").run(&script(&text, "replay", REPLAY), &[("ASKED", "1.1")]);
    assert_eq!(asked.code, 0, "{}", asked.said);
    assert_eq!(asked.outputs["release"], "1.1-arf-1");

    // The tag the line ships is built again when a person names it: its next build.
    let shipped = start(&f, "shipped").run(&script(&text, "replay", REPLAY), &[("ASKED", "1.0")]);
    assert_eq!(shipped.code, 0, "{}", shipped.said);
    assert_eq!(shipped.outputs["release"], "1.0-arf-2");

    // A tag of an older series is not.
    let old = start(&f, "old").run(&script(&text, "replay", REPLAY), &[("ASKED", "0.9.5")]);
    assert_eq!(old.code, 0, "{}", old.said);
    assert!(old.said.contains("nothing to do for 0.9.5"), "{}", old.said);
    assert_eq!(old.outputs.keys().collect::<Vec<_>>(), ["dir"]);
}

#[test]
fn what_is_typed_as_a_tag_names_no_output_and_runs_nothing() {
    let text = text();
    let f = with_a_new_tag();
    let marker = f.root.join("ran");
    for (n, typed) in [
        "no-such-tag".to_string(),
        "1.1\ncommit=0000000000000000000000000000000000000000".to_string(),
        format!("$(touch {})", marker.display()),
        format!("1.1; touch {}", marker.display()),
        "--help".to_string(),
        "../1.1".to_string(),
    ]
    .into_iter()
    .enumerate()
    {
        let job = start(&f, &format!("typed-{n}"));
        let ran = job.run(&script(&text, "replay", REPLAY), &[("ASKED", &typed)]);
        assert_ne!(ran.code, 0, "{typed:?}: {}", ran.said);
        assert_eq!(ran.outputs.keys().collect::<Vec<_>>(), ["dir"], "{typed:?}");
        assert!(!marker.exists(), "{typed:?} ran");
    }
}

#[test]
fn another_commit_than_the_one_that_was_tested_is_not_built_and_not_published() {
    let text = text();
    let f = with_a_new_tag();
    let ran = start(&f, "replay").run(&script(&text, "replay", REPLAY), &[("ASKED", "")]);
    let before = f.remote_refs();
    let real = handed_on(&ran);
    let other_commit = git_in(&f.remote, &["rev-parse", "refs/heads/main"]);
    let other_date = (ran.outputs["date"].parse::<u64>().unwrap() + 1).to_string();
    let swap = |name: &str, value: &str| -> Vec<(String, String)> {
        real.iter()
            .map(|(n, v)| {
                let v = if *n == name { value } else { v };
                (n.to_string(), v.to_string())
            })
            .collect()
    };
    for (what, values) in [
        ("another commit", swap("COMMIT", &other_commit)),
        ("another date", swap("DATE", &other_date)),
        ("another release", swap("RELEASE", "1.0-arf-1")),
    ] {
        let values: Vec<(&str, &str)> = values
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        for of in ["build", "publish"] {
            let job = start(&f, &format!("{of}-{}", what.replace(' ', "-")));
            let again = job.run(&script(&text, of, AGAIN), &values);
            assert_ne!(again.code, 0, "{of}, {what}: {}", again.said);
            if of == "build" {
                // Nothing of the other commit is checked out to be built.
                assert_eq!(
                    job.git(&["rev-parse", "HEAD"]),
                    git_in(&f.remote, &["rev-parse", "refs/heads/main"]),
                    "{what}"
                );
            }
        }
        // And the last step refuses by itself, should the one before it ever be skipped.
        let job = start(&f, &format!("publish-alone-{}", what.replace(' ', "-")));
        let published = job.run(&script(&text, "publish", "Publish"), &values);
        assert_ne!(published.code, 0, "{what}: {}", published.said);
        assert_eq!(f.remote_refs(), before, "{what}");
    }
}

#[test]
fn the_token_is_given_to_this_fork_s_address_and_to_no_other() {
    let text = text();
    let f = Fixture::adopted();
    let job = start(&f, "sign-in");
    let origin = "https://github.com/some-owner/some-fork";
    job.git(&["remote", "set-url", "origin", origin]);
    // All of the step but its last line, which pushes.
    let whole = script(
        &text,
        "publish",
        "Let git sign in to this repository and see that it may write",
    );
    let (setting, push) = whole.trim_end().rsplit_once('\n').unwrap();
    assert_eq!(
        push,
        r#"git push --dry-run origin "$GITHUB_SHA:refs/heads/arf-ci/may-this-job-write""#
    );
    let env = [
        ("GITHUB_SERVER_URL", "https://github.com"),
        ("GITHUB_REPOSITORY", "some-owner/some-fork"),
        ("GH_TOKEN", "the-token-of-this-run"),
    ];
    let ran = job.run(&format!("{setting}\n"), &env);
    assert_eq!(ran.code, 0, "{}", ran.said);
    let settings = std::fs::read_to_string(job.work.join(".git/config")).unwrap();
    assert!(
        !settings.contains("the-token-of-this-run"),
        "no copy is kept"
    );
    let asked = |url: &str| {
        let ask = format!(
            "printf 'url=%s\\n\\n' '{url}' | GIT_TERMINAL_PROMPT=0 GIT_ASKPASS= git credential fill"
        );
        job.run(&ask, &env)
    };
    let own = asked(origin);
    assert_eq!(own.code, 0, "{}", own.said);
    assert!(
        own.said.contains("username=x-access-token\n"),
        "{}",
        own.said
    );
    assert!(own.said.contains("password=the-token-of-this-run\n"));
    for other in [
        "https://github.com/some-owner/some-fork-of-another-name",
        "https://github.com/some-owner/upstream.git",
        "https://github.com/another-owner/some-fork",
        "https://gitlab.example/some-owner/some-fork",
        "http://github.com/some-owner/some-fork",
    ] {
        let ran = asked(other);
        assert_ne!(ran.code, 0, "{other}: {}", ran.said);
        assert!(!ran.said.contains("the-token-of-this-run"), "{other}");
    }
    // A checkout that came from somewhere else is not signed in at all.
    job.git(&[
        "remote",
        "set-url",
        "origin",
        "https://github.com/another/place",
    ]);
    let ran = job.run(&format!("{setting}\n"), &env);
    assert_ne!(ran.code, 0, "{}", ran.said);
}

#[test]
fn only_the_job_that_publishes_can_write_and_it_runs_nothing_of_the_checkout() {
    let text = text();
    assert!(text.contains("\npermissions: {}\n"));
    for of in ["replay", "build"] {
        let lines = job(&text, of);
        assert!(code(&lines).contains(&"contents: read"), "{of}");
        for word in ["write", "GH_TOKEN", "github.token", "secrets."] {
            assert!(
                !code(&lines).iter().any(|l| l.contains(word)),
                "{of}: {word}"
            );
        }
        assert!(code(&lines).contains(&"persist-credentials: false"), "{of}");
    }
    let publish = job(&text, "publish");
    let lines = code(&publish);
    assert!(lines.contains(&"contents: write"));
    assert!(lines.contains(&"persist-credentials: false"));
    assert!(lines.contains(&"needs: [replay, build]"));
    assert!(!text.contains("secrets."));
    for word in [
        "arf/ci",
        "arf/tests",
        "build.sh",
        "$packages",
        "make ",
        "meson",
        "cargo",
        "eval",
        "source ",
    ] {
        assert!(
            !lines.iter().any(|l| l.contains(word)),
            "publish has `{word}`"
        );
    }
    // Every script of the job, word for word.
    let scripts: Vec<String> = [
        "Update and install git",
        "Make the checkout this job's own",
        "Get the program",
        AGAIN,
        "Let git sign in to this repository and see that it may write",
        "Publish",
    ]
    .iter()
    .map(|name| script(&text, "publish", name))
    .collect();
    assert_eq!(scripts[0], "pacman -Syu --noconfirm --needed git\n");
    assert_eq!(
        scripts[1],
        "chown -R \"$(id -u):$(id -g)\" \"$GITHUB_WORKSPACE\"\n"
    );
    assert_eq!(
        scripts[3],
        "arf-forks fetch-upstream\n\
         arf-forks candidate --tag \"$TAG\" --date \"$DATE\"\n\
         test \"$(git rev-parse --verify \"refs/arf/candidates/$RELEASE^{commit}\")\" = \"$COMMIT\"\n\
         arf-forks verify --candidate \"$RELEASE\"\n"
    );
    assert_eq!(
        scripts[5],
        "arf-forks publish --release \"$RELEASE\" --expect \"$COMMIT\"\n"
    );
    let named = publish
        .iter()
        .filter(|l| l.starts_with("      - name: "))
        .count();
    assert_eq!(named, scripts.len(), "a step that is not looked at here");
    // The token: in the two last steps, and upstream is fetched before either.
    let at = |word: &str| lines.iter().position(|l| l.contains(word)).expect(word);
    assert_eq!(
        lines.iter().filter(|l| l.contains("github.token")).count(),
        2
    );
    assert!(at("arf-forks fetch-upstream") < at("github.token"));
}

#[test]
fn publishing_waits_for_a_build_that_passed() {
    let text = text();
    let publish = job(&text, "publish");
    let when = "if: needs.replay.outputs.tag != '' && needs.build.result == 'success'";
    for name in [AGAIN, "Publish"] {
        assert_eq!(step(&text, "publish", name)[0].trim(), when, "{name}");
    }
    assert!(code(&publish).contains(
        &"if: always() && needs.replay.result == 'success' && (needs.build.result == 'success' || needs.build.result == 'skipped')"
    ));
    let build = job(&text, "build");
    assert!(code(&build).contains(&"if: needs.replay.outputs.tag != ''"));
    assert!(code(&build).contains(&"needs: replay"));
}

#[test]
fn the_three_jobs_get_the_same_program_by_its_checksum() {
    let text = text();
    let get: Vec<String> = ["replay", "build", "publish"]
        .iter()
        .map(|of| script(&text, of, "Get the program"))
        .collect();
    assert_eq!(get[0], get[1]);
    assert_eq!(get[0], get[2]);
    let lines: Vec<&str> = get[0].lines().collect();
    assert!(lines[0].ends_with("/releases/download/$ARF_FORKS_VERSION/arf-forks-x86_64-linux"));
    assert!(lines[1].starts_with("curl --proto '=https' --tlsv1.2 -sSfL "));
    assert_eq!(
        lines[2],
        r#"echo "$ARF_FORKS_SHA256  $RUNNER_TEMP/arf-forks" | sha256sum --check --strict"#
    );
    assert!(lines[3].starts_with("install -m 755 "), "after the check");
    // The checksum line for real: the right file passes, another does not.
    let f = Fixture::adopted();
    let job = start(&f, "checksum");
    std::fs::write(job.temp.join("arf-forks"), "the binary\n").unwrap();
    let sum = "a1c4a8d3e0b4d2f8f0c7c7b0e0d9a1ad0d6a4a1d1c1e7a6b5d0f6e2e1a3b2c4d";
    let wrong = job.run(&format!("{}\n", lines[2]), &[("ARF_FORKS_SHA256", sum)]);
    assert_ne!(wrong.code, 0);
    let right = job.run(
        &format!(
            "ARF_FORKS_SHA256=$(sha256sum < \"$RUNNER_TEMP/arf-forks\" | cut -d' ' -f1)\n{}\n",
            lines[2]
        ),
        &[],
    );
    assert_eq!(right.code, 0, "{}", right.said);
}

#[test]
fn a_fork_fills_in_three_values_and_nothing_else() {
    let text = text();
    for mark in ["@ARF_CRON@", "@ARF_FORKS_VERSION@", "@ARF_FORKS_SHA256@"] {
        assert_eq!(text.matches(mark).count(), 1, "{mark}");
    }
    assert_eq!(text.matches('@').count(), 6 + 6, "three marks, six actions");
    let typed: Vec<&str> = text.lines().filter(|l| l.contains("inputs.")).collect();
    assert_eq!(
        typed,
        [
            "run-name: arf take upstream ${{ inputs.tag }}",
            "          ASKED: ${{ inputs.tag }}"
        ]
    );
    // No script has an expression in it: what a run is given reaches bash as a variable.
    for of in ["replay", "build", "publish"] {
        let lines = job(&text, of);
        for name in lines
            .iter()
            .filter_map(|l| l.strip_prefix("      - name: "))
        {
            let lines = step(&text, of, name);
            if lines.iter().any(|l| l.starts_with("        run:")) {
                assert!(!script(&text, of, name).contains("${{"), "{of}: {name}");
            }
        }
    }
    let used: Vec<&str> = text.lines().filter(|l| l.contains("uses:")).collect();
    assert_eq!(used.len(), 6);
    for line in used {
        let id = line.split_once('@').unwrap().1.split_whitespace().next();
        assert!(id.is_some_and(|id| id.len() == 40), "{line}");
        assert!(line.contains("uses: actions/"), "{line}");
    }
}

#[test]
fn the_step_names_tell_the_watcher_where_a_run_failed() {
    // src/watch/classify.rs reads the name of the step that failed.
    let text = text();
    for (of, name) in [("replay", REPLAY), ("build", "Build and test")] {
        assert!(!step(&text, of, name).is_empty());
    }
    assert!(REPLAY.to_lowercase().split(' ').any(|w| w == "replay"));
    assert!(!AGAIN
        .to_lowercase()
        .split(' ')
        .any(|w| ["replay", "build", "test"].contains(&w)));
}
