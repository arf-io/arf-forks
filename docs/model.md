# The model

## Words

- **Upstream tag `T`**: a tag of the upstream project whose whole name matches the fork's pattern,
  such as `51.2`, `52.alpha` or `v0.1.16`, and does not end in `-arf-<digits>`.
- **Series**: our patch commits. Its head `S` is a commit such that `T..S` is a linear run of
  commits without merges, directly on `T`. It may be empty.
- **Line**: a branch of the fork that holds releases. `main` is what the distribution ships and takes
  the upstream tags that continue it. `next` takes the tags of future releases.
- **Release**: a tag `T-arf-N` on a release commit `M` of a line (see "What is a release"). `N` is
  the build number.
- **Stray**: a tag of that form that is no release.

## The release commit

`M` has exactly two parents, in this order:

1. `P1`, the head of the line before this release. For the first release on `next` it is the head of
   `main`.
2. `P2`, the series head `S`.

Its tree is the tree of `S`, with the fork's owned files taken from `P1`, the agents file placed by
the rule below, and one new entry in the change log. Its author and committer are the configured
identity, its date is given, and its message names the upstream tag, the series, the line and the
previous release. The same inputs give the same commit id.

Two releases on `main`, then one on `next`:

    upstream      1.0 --------- 1.1                 2.alpha
                   |             |                     |
    series         a---b=S1      a'--b'=S2             a''--b''=S3
                        \              \                    \
    main      F ------- M1 ----------- M2                    \
                     1.0-arf-1      1.1-arf-1                 \
                                       \                       \
    next                                +-------------------- M3
                                                           2.alpha-arf-1

`F` is the commit with the fork's own files. `M2` has the parents `M1` and `S2`; `M3` has the
parents `M2` and `S3`. `git log --first-parent next` reads `M3 M2 M1 F`; `git log 1.1..M2^2` reads
`b' a'`.

## The committer

The committer of every series commit is the configured identity; the author may be anyone. The
replay writes it that way. A series handed in (`candidate --series`, `adopt`) that has another
committer is refused as `foreign-committer` (exit 2), naming the first such commit. With
`--recommit` the program re-creates each commit in order on the upstream tag with the same tree,
author, author date and message, the configured identity as committer and the author date as
committer date, so the ids are the same each time; the report lists old and new ids. A series
whose committers are right is taken unchanged.

A name is compared as git writes it: without `<`, `>` and newlines, and without blanks and
punctuation at its ends.

## Owned files

The fork's own files are listed in the configuration as path patterns: an exact file, a folder with a
trailing `/`, and `*` for any part of one path component. They live on the first-parent chain and are
never part of the series; a series commit that changes one is refused. An upstream tag that contains
such a path, or a file where an owned folder must be, is an error.

No series commit may change `AGENTS.md` or `AGENTS-override.md` at the root either, whichever of
the two is the fork's on that tag (`series-owned`): a patch's file of the other name would ship and
be taken for the fork's text by the next release, and upstream's `AGENTS.md` is upstream's to
change.

The patterns must cover `arf/fork.toml` and `ARF-README.md`, and must not cover the agents files.

## The agents file

The fork's instructions for coding agents are called `AGENTS.md` when the upstream tag has no
`AGENTS.md` at its root, and `AGENTS-override.md` when it has one; upstream's file then stays as it
is. The text comes from `P1`: its `AGENTS-override.md`, or else its `AGENTS.md` when the upstream tag
of the newest release below `P1` had none. If upstream has both names, there is no place for ours and
that is a collision.

Before the first release nothing says where `P1`'s `AGENTS.md` came from. It counts as ours unless
some upstream tag has the very same file.

## The change log

`ARF-README.md` holds the line `<!-- arf:changelog -->`. A release inserts one entry right after it,
newest first:

    - **<T>-arf-<N>** (<YYYY-MM-DD>): upstream <T>; <k> patches, <note>

A series of one reads `1 patch`, as the release commit's message reads `Series: 1 commit`. Releases
composed earlier say `1 patches`; `verify` accepts that spelling for a series of one.

The date is the release date in UTC, so another day also gives another tree. The note is the one
given with `--note`; otherwise `carried unchanged` when every patch of the previous series is there
with the same patch-id, and `replayed` when not. The first release (`adopt`) has no note.

The log is public and its lines go into pull requests, so a given note is one line of at most 300
characters: letters (of any language, with their combining marks), the digits `0` to `9`, spaces
and `. , ; : ( ) - _ / ' + =`. Anything else is a usage error that names the first such character
and its position, counted in characters from 1.

## Replay

Each commit of the previous series is cherry-picked in order onto the new tag, without a work tree
(`git merge-tree` and `git commit-tree`). Author, date and message are kept; the committer is the
configured identity at the author's date. A patch that upstream already has becomes empty, is dropped
and is reported. A conflict stops the replay and names the patch and the files.

The replay runs in a git folder made for it, over the repository's objects: it has no
configuration, `info/attributes`, refs or work tree of its own to offer, the user's and the
system's configuration and attributes are not read, and `merge.renames`,
`merge.directoryRenames`, `merge.conflictStyle`, `merge.renameLimit` and `diff.renameLimit` are
fixed. Attributes come from the tree a commit is replayed onto (`--attr-source`, git 2.41) and from
nowhere else; those that upstream's own tree declares do apply, `merge=union` among them, and that
is deterministic. A merge driver named there is not defined, so it merges as text does.

## What is a release

A tag name proves nothing: whoever can create tags on the fork can write any. A tag `<T>-arf-<N>`
of the fork's remote is a release if and only if

1. its commit is on the first-parent chain of the remote head (`refs/remotes/<remote>/<line>`) of a
   configured line,
2. that commit has exactly two parents,
3. `refs/arf/upstream/<T>` exists and is an ancestor of the second parent, and
4. the commit records the tag's name, in its subject `Release <name>`.

Every other tag of that form is a **stray**. `status` lists it with the first of these that fails.
`plan`, `candidate` and `adopt` warn once for each and otherwise ignore it: it releases no upstream
tag, counts for no build number and is no line's shipped release. `verify` fails on it (`stray`).
`publish` refuses (exit 7) when the name it would publish is taken on the remote, and says that a
stray tag is in the way; a person has to delete it. A second tag of another name on a release
commit fails 4. A release of an unknown upstream tag fails 3.

The first parents of a line's head are read from the remote's line, which the forge protects. A
line that is rewritten orphans the releases it drops: they become strays.

## Build numbers and lines

`N` is one more than the highest `N` of a release of `T`, and at least the floor configured for
`T`. Strays do not count.
Candidates do not count, so building the same candidate again gives the same name.

With `U` the upstream tag of `main`'s newest release, a tag `T` is new when its version is greater
than `U`'s and no release exists for it. Older and equal versions are ignored.

That is the whole rule for `main`. A tag that belongs to `next` has one more condition: it is also
newer than the newest upstream tag that `next` has released, anywhere in its history. One that is
not is **passed over**: `status` lists it under that heading, `plan` does not offer it, and
`candidate` answers exit 4, also with `--line next`. `candidate --line main` still takes it, which
is how `main` enters a series newer than its own but older than what `next` has. A backlog is
therefore taken oldest first (`plan --all`); publishing a newer tag first passes the older ones
over.

The **series key** of a tag is what the one capture group of `upstream.series` captures in its name.
A new tag belongs to `main` if and only if its key equals `U`'s. Then `U`'s commit must also be an
ancestor of `T`'s; if it is not, `T` is refused as `not-a-continuation` (exit 2) and never moved to
`next`. `status` and `plan` still list the other tags. Every other new tag belongs to `next`.

Ancestry alone cannot tell the lines apart: GTK and GNOME tag their `.0` releases on the development
branch, so the next development tag descends from the shipped release. It follows that `main`
enters a new series only when a person builds it there with `candidate --tag T --line main`.

A tag that matches `upstream.tags` but has no series key is a configuration error that names it.

| project | `upstream.series` | tags and keys |
| ------- | ----------------- | ------------- |
| GNOME   | `'^(\d+)\.'`      | 51.2, 51.3 are 51; 52.alpha, 52.0 are 52 |
| GTK     | `'^(\d+\.\d+)\.'` | 4.22.0, 4.22.1 are 4.22 |
| one line | `'^v(\d+)\.'`    | v0.1.16 is 0 |

On `next` the series replayed is that of `next`'s newest release, or `main`'s newest when `next`
does not exist yet or `main` has a newer version. `P1` is the head of `next` if it exists.

Versions are compared as pacman's `vercmp` does: a leading `v` is dropped, the name is split into
runs of digits and of letters, numbers are newer than letters, and a longer name is newer when its
next run is a number and older when it is letters.

`candidate --line` overrides the computed line, with no ancestry check. Without it, a tag that already has a release is built
again on the line that release was made for.

A shallow repository is refused (exit 2, naming `git fetch --unshallow`) when a commit its history
ends at can be reached from a line head, a release, an upstream tag or a candidate. A cut that none
of these reaches does not matter. The test is on the side of refusing: it does not ask how much of
that history this command would have read.

## A line with nothing to go on from

What a line ships is the newest release on its first-parent chain. The search ends without one at
a release commit (two parents, subject `Release <T>-arf-<N>`) that no release names, because its
tag is gone or is a stray: an older release does not stand in for it. So it does when the chain
holds no release at all.

Whose the agents file is in such a head is still told by the upstream commit that the lost release
records in its message, for `adopt` and `verify` alike.

`status` shows such a line as `no release yet`. `plan` stops when `main`, or a `next` that exists,
is one; `candidate` stops when the line it composes for is one, or when it has to compute the line
and `main` is one. Both end with exit 2 (`no-release`) and say that the first release of a line is
made with `adopt`, which works for exactly this case. A `next` that does not exist yet is started
from `main`, so it needs `main`'s release. `verify` reports a release commit that nothing names as
a broken `head` of its line.

## Publishing

`publish` and `verify --candidate` first work out, from the state as just brought, what `candidate`
would compose from now on the candidate's line: the first parent (the line's head; `main`'s for a
`next` yet to be made) and the release whose series is replayed (none where only `adopt` goes on).
When the candidate's first parent or its `Previous:` differs, or the line is gone, they end with
exit 7, "composed against a state that has moved", saying which. Compose the candidate again. So a
candidate of `next` is stale once `main`, from which it would start or whose newer series it would
take, has moved. Only then are the invariants checked: exit 6 means the candidate is wrong in
itself.

`publish` looks the candidate ref and upstream's tag up once. The object ids it got are what is
verified and pushed, whatever the refs say a moment later.

The push is one atomic push with a lease on every ref it writes: the line has to be where it was
seen (or still not there, for one to be made), and the release tag and a missing upstream tag still
missing. So a line that is rewound or deleted meanwhile is not put back; the push is refused (exit
7). The new head descends from the expected one, which is checked before: no lease ever makes a
line move backwards or sideways.

## Which refs are read

| what | where | written by |
| ---- | ----- | ---------- |
| upstream's tags | `refs/arf/upstream/<T>` | `fetch-upstream`, from `upstream.url` |
| release tags of the remote, strays among them | `refs/arf/releases/<T>-arf-<N>` | every command, from the remote's tags; `publish` |
| the lines on the remote | `refs/remotes/<remote>/<line>` | every command; `publish` |
| candidates | `refs/arf/candidates/<release>` | `candidate`, `adopt` |
| local branches and tags | `refs/heads/`, `refs/tags/` | people; `publish` adds its release tag and moves the line's branch |

Who can create a tag in the fork must not be able to choose what is released, so an upstream tag is
only ever one that came from upstream, and a release only ever one the fork's remote has. Tags in
`refs/tags` say nothing about upstream.

Every command first brings the remote's branches and release tags: what is gone there is gone here.
`--no-sync` skips that. The head of a line is its remote-tracking branch. A local branch counts only
in a repository without the remote, and for the main line while the remote has none, as before a
fork's first release. A local `next` says nothing: the line is made from the main line's head. The configuration is read from the head of the line being worked on. To learn the names
of the lines in the first place it is read from the remote's `main`, or from `--config-from REF`
when given. With a remote there is no other source: where the remote's `main` has no settings the
command stops (exit 2) and asks for `--config-from`, whatever is checked out or branched here. A
repository without the remote reads its own `main`, else `HEAD`.

A fork's first release therefore needs either `main` with `arf/fork.toml` pushed to the remote, or
`--config-from REF` on the `publish` that follows `adopt`. `adopt` itself reads the settings at the
head of the line it is given, which may then be the local branch.

A tag of the fork or of upstream whose name is not UTF-8 is passed over with a warning.

## The upstream address

The address comes from a file in the fork, so it is not trusted to be harmless. `upstream.url` must
begin with `https://`; anything else is a configuration error. For the tests,
`ARF_FORKS_ALLOW_LOCAL_UPSTREAM=1` also permits an absolute path or `file://`.

A caller that knows the address pins it with `--upstream-url URL` or `ARF_FORKS_UPSTREAM_URL` (the
option wins; set and empty is a pin that nothing matches). A command that would use the address
then fails as `upstream-url-differs` (exit 2), showing both, unless the settings name exactly it.
`fetch-upstream` is the one command that uses it.

Listing and fetching upstream, and only that, runs git without the user's and the system's
configuration and without the variables that stand in for it, with `GIT_TERMINAL_PROMPT=0`, and
with every protocol off but `https` (and `file` under the test variable). The configuration of the
repository itself (`.git/config`) still applies: whoever can write it can already run anything
there. Commands against the fork's own remote keep the normal environment, which holds the user's
credentials.

No git the program starts may ask a person anything: each has `GIT_TERMINAL_PROMPT=0` and no
askpass program. A call over the network has a deadline, `ARF_FORKS_NET_TIMEOUT` seconds (300).
When it passes, git and everything it started are killed and the command says that it was the
deadline: exit 7 for the fork's remote, exit 2 for upstream. After a push ended this way it is not
known whether it arrived. A push is never signed, and the hooks of the place the program runs in
apply to it: one that refuses ends the command with exit 7 and its output.

## One run at a time

A command that can write refs holds a lock on `arf-forks.lock` in the repository's common git
folder until it ends; with `--no-sync`, `status`, `plan`, `verify` and `series` write none and
take none. A second run waits `ARF_FORKS_LOCK_WAIT` seconds (60) and then ends with exit 1,
naming the holder's process. The lock is the kernel's, so it goes with the process however that
ends. Temporary index files and replay folders of processes that are gone are removed at start.
The lock holds against other runs of this program, not against a person or a tool using git.

## Trust boundaries

| what | trusted | why, or what stands against it |
| ---- | ------- | ------------------------------ |
| the clone's `.git/config` and hooks | yes | whoever writes them can already run anything; they apply to every command, the upstream fetch included |
| the hooks of the environment a push runs in, `pre-push` among them | yes, and not skipped, except by `promote` | they are the policy of that place: a push they refuse ends with exit 7. `promote` runs in a checkout of a pull request with the deploy key, where a hooks path can be that request's content, so its push passes `--no-verify` |
| `ssh` as the user set it up | as far as the deadline | it may still ask at the terminal; the deadline ends that |
| the caller's pin of the upstream address | yes | it decides which address is used |
| the heads of the lines on the fork's remote | yes, as far as the forge protects them | they say what was released, and their `arf/fork.toml` is the configuration |
| tag names on the fork | no | a release is what the line's history bears out; the rest are strays |
| the upstream address in the fork's settings, when a pin is given | no | it must equal the pin |
| upstream's tag names | no | only names that match `upstream.tags` are taken, none of the form of a release, into `refs/arf/upstream` |
| the user's and the system's git configuration, during the upstream fetch | no | not read |
| the text of `--note` | no | one line of a small character set, at most 300 characters |

Without a pin the address in the settings is taken, limited as under "The upstream address".

## Upstream's tags

`fetch-upstream` lists upstream's tags and fetches those that match `upstream.tags`, each by its
name. One named like a release (`…-arf-<digits>`) is skipped with a warning. Other tags of upstream
are not looked at.

A tag that is here is not moved. When upstream's now leads to another commit, the others are still
fetched and the command ends as `upstream-tag-moved` (exit 2), naming the tag, both commits and
whether a release of it exists. `--accept-moved T` takes the new one. A release of the old tag stays one only if the new commit
is still in the history of its series (the tag moved backwards); its series then starts at the
commit its message records. Otherwise it is a stray (rule 3): a line whose newest release it was
has none until a series on an upstream tag is taken with `adopt`.

`publish` adds the upstream tag to the remote as `refs/tags/<T>` when the remote lacks it. If the
remote's `refs/tags/<T>` is another than upstream's, nothing is pushed (exit 7).

## Invariants

`verify` names each broken invariant by these words:

| name | holds when |
| ---- | ---------- |
| `parents` | `M` has two parents |
| `tag` | the upstream tag of the release name is in `refs/arf/upstream` and matches the pattern |
| `identity` | the release commit's author and committer are the configured identity |
| `series-committer` | the committer of every series commit is the configured identity |
| `series-linear` | `P2` is the tag plus a linear run of commits without merges |
| `series-owned` | no series commit changes an owned file or the agents file |
| `collision` | upstream has no path where the fork's own files are |
| `tree` | outside owned files and the agents file, `M` equals `P2` |
| `owned` | the owned files of `M` are those of `P1`, apart from the change log |
| `changelog` | `ARF-README.md` differs from `P1`'s by exactly this release's entry |
| `agents` | the agents file is placed by the rule |
| `first-parent` | `P1` was a head of the line, with only the fork's own changes since its release |
| `stray` | no tag of the remote has the form of a release and is none |
| `head` | a line's head has only the fork's own changes on top of its newest release |

## Configuration

`arf/fork.toml`. An unknown key is an error.

    [fork]
    name = "mutter"
    [upstream]
    url = "https://gitlab.gnome.org/GNOME/mutter.git"
    tags = '^\d+\.(alpha|beta|rc|\d+)(\.\d+)*$'
    series = '^(\d+)\.'
    [lines]
    main = "main"
    next = "next"
    [identity]
    name = "Some Name"
    email = "name@example.org"
    [owned]
    paths = ["ARF-README.md", "arf/", ".github/README.md", ".github/workflows/arf-*.yml"]
    [release.first_build]
    "51.2" = 8
