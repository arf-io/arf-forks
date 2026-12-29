# arf-forks

Keeps the Arf! Arch! forks of upstream projects current.

Arf! Arch! carries patches to a handful of upstream projects (mutter, gnome-shell, gtk, two kernel
module projects, apfs-fuse). Each lives in a fork of its upstream. This program moves a fork forward
when upstream publishes a tag: it replays our patch commits on their tag, composes a release of the
fork, verifies it and publishes it. The forks' workflows, the watcher service (`docs/watcher.md`;
only its dry run exists) and a person at a terminal use the same program.

It needs git 2.41 or newer. Build it with `cargo build --release`; test it with `cargo test`. The
tests make their own repositories under `TMPDIR` and use no network.

## The model in short

- A **series** is our patches: a linear run of commits directly on an upstream tag `T`.
- A **line** is a branch that holds releases: `main` (what the distribution ships) and `next`
  (future releases).
- A **release** is a tag `T-arf-N` on a commit with two parents: the line's previous head, then the
  series. Its tree is the series' tree with the fork's own files added and one change log entry.

So a line only ever fast-forwards, `git log --first-parent <line>` lists the releases, and
`git log T..<release>^2` lists the patches. The whole model is in [docs/model.md](docs/model.md).
The fork's configuration is `arf/fork.toml`, described there too.

A tag name alone releases nothing: a `-arf-` tag counts only when the line's history bears it out.
Any other one is a **stray**, listed by `status`, warned about by `plan`, `candidate` and `adopt`,
and a failure of `verify`. The rule is in the model.

## Commands

`--version` (`-V`) prints `arf-forks <version> (<commit>)`: the commit it was built from, with
`-dirty` when the tree had changes, or `unknown` when built without git or outside a checkout.

Every command works in the git repository given with `-C DIR` (default: the current folder).
`--remote NAME` names the fork's remote (default `origin`). `--config-from REF` says where to read
`arf/fork.toml` before the names of the lines are known; without it the remote's `main` has to hold
it, as before a fork's first release is published (then `--config-from main` reads the local one).

Every command but `promote` (below) first brings the remote's branches and release tags; `--no-sync` works with what is
here (offline use and tests).

The first release of a fork, from a series made by hand:

    arf-forks adopt --tag 51.2 --series patches --line main

Where the lines stand and which upstream tags are new:

    arf-forks status --json

Get upstream's tags, into `refs/arf/upstream/`. Tags of the fork itself are never taken for
upstream's. A tag that is here already is not moved; when upstream moved one, the command says so
(`upstream-tag-moved`, exit 2) and `--accept-moved T` takes the new one:

    arf-forks fetch-upstream

`upstream.url` must begin with `https://`. That fetch runs without the user's and the system's git
configuration and asks for nothing. `--upstream-url URL` (or `ARF_FORKS_UPSTREAM_URL`) pins the
address: the settings must name the same one. `ARF_FORKS_ALLOW_LOCAL_UPSTREAM=1`, for tests, also
permits a folder or `file://`.

Git is let ask for no password or passphrase (`ssh` may still ask at the terminal), and a call over the network is stopped after
`ARF_FORKS_NET_TIMEOUT` seconds (300): exit 7 for the fork's remote, 2 for upstream.

Runs in one repository take turns; a second one waits `ARF_FORKS_LOCK_WAIT` seconds (60).

A new tag of the series `main` ships (by `upstream.series`) belongs to `main`, every other one to
`next`. To move `main` to a new series, build its first tag with `candidate --tag T --line main`.
Once `next` has released a tag, older unreleased ones of its own are passed over.

What to build now: the newest new tag of each line, or with `--all` every new tag, oldest first.
With `--json` the answer is an array of `{tag, line, release, previous}`, empty when there is
nothing to do:

    arf-forks plan --json

Build a release commit and keep it as `refs/arf/candidates/<release>`. No branch, tag or work tree
changes. `--series REF` hands in an adapted series instead of replaying the previous one. Its
commits have to be committed by the fork's identity; `--recommit` re-creates them that way:

    arf-forks candidate --tag 51.3 --report report.json

`--note TEXT` replaces the change log's note. It is one plain line: letters, digits, spaces and
`. , ; : ( ) - _ / ' + =`, at most 300 characters.

Push the line, the release tag and, if the remote lacks it, the upstream tag, all in one atomic
push:

    arf-forks publish --release 51.3-arf-1 --expect 3f2a9c1d

Check the invariants of a release, a candidate or everything:

    arf-forks verify --all

Show the patches of a release, or how they differ from another release's:

    arf-forks series --release 51.3-arf-1 --range-diff 51.2-arf-1

The dry run of the watcher reads GitHub through `gh`, says what the service would do about the failed
workflow runs, and changes nothing. It needs no repository:

    arf-forks watch --once --dry-run [--config watch.toml] [--dry-run-state DIR] [--json]

The settings are 6.1 of `docs/watcher.md`. One pass writes briefs for at most `service.max_briefs`
jobs (40), the oldest first, and says how many it left. The program is built against the system's SQLite library.

## Promote

    arf-forks promote --into LINE --head COMMIT --head-name BRANCH --expect-base COMMIT \
              --push-to URL --identity "Name <email>" [--tag-scheme date] [--date YYYY-MM-DD] \
              [--dry-run] [--json]

When the checks of a pull request have passed, this makes its merge commit under the identity
that is given, tags it and pushes both. The command decides and the CI job only passes facts in.
It works in any checkout with the full history (a full clone, not a partial one): it needs no
`arf/fork.toml` and no configured remote.

Two promotions are allowed:

| `--into` | `--head-name` | tag |
| -------- | ------------- | --- |
| `integration` | `development` | `vYYYY.MM.DD-rc.1`, then `-rc.2`, ... |
| `main` | `integration` | `vYYYY.MM.DD`, then `vYYYY.MM.DD.1`, `.2`, ... |

The tag is lightweight and sits on the merge commit. Its number is the day's highest of that kind
on the remote plus one, so versions only go up and a gap is never filled; the name without a number
is taken only when the day has no tag of that kind (with `v2026.12.28.1` there, the next is
`v2026.12.28.2`). A tag that exists is never moved or deleted. The day is the local day on
which the merge commit is made, or `--date`. `date` is the only `--tag-scheme`, and the default.

`--head` and `--expect-base` are full 40-character ids: what was checked, and what it was checked
against. `--push-to` is a URL or a path, not the name of a remote; the line, the branch and the
tag names are read from there. The merge commit is always a real one, also where a fast-forward
would do: its parents are the base and then the head, its tree is the head's, its message is
`Merge BRANCH into LINE`, and author and committer are `--identity`, dated now. The line and the
tag go in one atomic push. Nothing is forced: the line is written under a lease
(`--force-with-lease`) that holds it to `--expect-base`, which the merge commit descends from, so a
line that was rewound, moved on or deleted meanwhile refuses the push. No branch or tag of the
checkout changes. The push does not run the checkout's `pre-push` hook, which could be content of
the pull request (a local guard hook does not see this push either; that is intended, the command
is the gate). When a push fails, the remote is listed again, as the answer can be lost on the way
back: the promotion is reported as done when the line and the tag are both at the merge commit, and
as refused only when neither is. A user name or token in `--push-to`
(`https://user:token@host/...`) reads `***` in every message.

`--dry-run` does everything but the push; the commit object is made. The answer has one fact a
line, or with `--json` is one object: `into`, `head_name`, `base`, `head`, `merge_commit`, `tag`,
`pushed`.

A refusal changes nothing on the remote and no branch or tag here:

| refused | exit |
| ------- | ---- |
| another pair than the two above | 2 |
| `--identity` is not `Name <email>`, or git would write it otherwise (a name ending in `.`) | 2 |
| an abbreviated id, a `--date` that is no day, another `--tag-scheme` | 2 |
| `--push-to` is the name of a remote of the checkout | 2 |
| git's configuration would rewrite `--push-to` (`url.*.insteadOf`, `url.*.pushInsteadOf`, `remote.<address>.url` or `.pushurl`) | 2 |
| the checkout is shallow and the history to merge is cut (`git fetch --unshallow`) | 2 |
| the merge of head into base conflicts | 3 |
| the head is in the line already | 4 |
| the merged tree is not the head's: the line has changes the head lacks | 6 |
| the line is not at `--expect-base`, or the branch is not at `--head` (it is looked at again just before the push) | 7 |
| the line or the branch is not on the remote (no line is created), or the remote cannot be read | 7 |
| the push is refused: the line moved, was rewound or deleted, the tag appeared, a hook says no | 7 |
| outcome unknown: the push failed and the remote cannot be listed, or has only one of the line and the tag at the merge commit | 7 |

## Releases

A release is the binary of one commit of `main` with its checksum. The workflow `release`
(`.github/workflows/release.yml`) makes it in the public repository, started by hand on `main` with the
version that `main` is (`v2026.12.29.2`). One job builds in `archlinux:base-devel`, the image the forks'
jobs run in, and can write nothing; a second job, which checks nothing out and runs nothing of the
project, checks the binary against its checksum and publishes `arf-forks-x86_64-linux` and `SHA256SUMS`.
It also sets the tag. A release that exists is never replaced, and the run refuses a version other
than the one the commit on `main` names in the first line of its message (`arf-forks 2026.12.29.2`).

A fork's workflow names a version and the SHA-256 of its binary, downloads the binary, refuses it
when the checksum differs and then makes it executable (a downloaded file is not). The binary needs
git and the system's SQLite library where it runs.

## The workflow in a fork

`fork/arf-take-upstream.yml` is the GitHub Actions workflow that takes upstream's new tags in a fork:
it replays the patches on the tag, builds and tests the result with the fork's `arf/ci/build.sh`, and
publishes the release. A fork gets a copy as `.github/workflows/arf-take-upstream.yml` with the three
marks filled in:

| mark | value |
| ---- | ----- |
| `@ARF_CRON@` | when it runs: a cron line in UTC, such as `23 4 * * *` |
| `@ARF_FORKS_VERSION@` | a release of this program, such as `v2026.12.29.2` |
| `@ARF_FORKS_SHA256@` | the SHA-256 of that release's `arf-forks-x86_64-linux` |

Its three jobs and what each may do are 5.3 of `docs/watcher.md`. The fork's `arf/ci/build.sh --deps`
prints the Arch packages the build needs, and `arf/ci/build.sh` builds and tests the checkout it is in.
A run is also started by hand, with or without a tag (`gh workflow run arf-take-upstream.yml`).

## Checks

`ci/test.sh` runs what a pull request into `integration` or `main` has to pass: `cargo fmt --check`,
clippy with warnings as errors, every test, and a floor for line coverage. Run it from anywhere in a
checkout; it needs `cargo-llvm-cov` and `llvm` besides what building needs, and `bash` and `jq` for
the tests that run the steps of the fork's workflow.

The floor is the higher of 70 and the number in `ci/coverage-floor` (a whole percent). When the
measured coverage is above that number, the script prints the command that raises it; commit the
result.

## Exit codes

| code | meaning |
| ---- | ------- |
| 0 | done |
| 1 | unexpected error |
| 2 | wrong arguments or configuration; also `not-a-continuation`, `foreign-committer`, `upstream-tag-moved`, `upstream-url-differs`, `no-release`, `upstream-deadline` |
| 3 | the replay hit a conflict; the two sides of `promote` conflict |
| 4 | nothing to do (`status`, `plan` without `--json`, `candidate` for an older tag, `watch` with no job, `promote` of a head that is in the line) |
| 5 | an owned path collides with upstream, or the series changes an owned file |
| 6 | verification failed, the series is not a linear run on the tag, or the merge of `promote` is not the tree that was checked |
| 7 | the remote moved, refused the push or cannot be read, the line moved since the candidate was composed, a tag differs, `promote` does not find its line or branch, or does not know whether its push arrived; `watch`: the report has an error line, for something that could not be read or used |
