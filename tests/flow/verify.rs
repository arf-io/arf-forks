//! Each tampering is caught by the invariant it breaks.

use crate::fixture::{commit, git_in, text, Fixture};

struct Good {
    f: Fixture,
    m: String,
    head: String,
    series: String,
}

fn good() -> Good {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("src/b.txt", "new\n")]);
    let report = f.candidate("1.1");
    let (m, head, series) = (
        text(&report["commit"]).to_string(),
        text(&report["head"]).to_string(),
        text(&report["series"]).to_string(),
    );
    f.ok(&["verify", "--candidate", "1.1-arf-1"]);
    Good { f, m, head, series }
}

impl Good {
    /// Put `forged` in the candidate's place and expect the invariant `id` to be named.
    fn caught(&self, forged: &str, id: &str) {
        self.f
            .git(&["update-ref", "refs/arf/candidates/1.1-arf-1", forged]);
        // A first parent that is not the line's head is seen before the invariants: such a
        // candidate is late, whatever else it is.
        let code = if id == "first-parent" { 7 } else { 6 };
        let run = self.f.exits(code, &["verify", "--candidate", "1.1-arf-1"]);
        let named = match code {
            6 => format!("{id}: 1.1-arf-1:"),
            _ => "composed against a state that has moved".to_string(),
        };
        assert!(run.err.contains(&named), "{id} expected: {}", run.err);
        // What does not verify is not published.
        let before = self.f.remote_refs();
        self.f.exits(code, &["publish", "--release", "1.1-arf-1"]);
        assert_eq!(self.f.remote_refs(), before);
    }

    fn with_files(&self, files: &[(&str, Option<&str>)]) -> String {
        let tree = self.f.altered_tree(&self.m, files);
        self.f.forge(&self.m, &tree, &[&self.head, &self.series])
    }
}

/// Releases are not rewritten, so the entry that said "1 patches" still verifies; no other count
/// may be spelled that way.
#[test]
fn an_entry_written_as_1_patches_still_verifies() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.1", &[("patch.txt", "ours\n")]);
    let report = f.candidate("1.1");
    let (m, head, series) = (
        text(&report["commit"]).to_string(),
        text(&report["head"]).to_string(),
        text(&report["series"]).to_string(),
    );
    let readme = f.show(&m, "ARF-README.md").unwrap();
    let old = readme.replace("1 patch,", "1 patches,");
    assert_ne!(old, readme);
    let tree = f.altered_tree(&m, &[("ARF-README.md", Some(&old))]);
    let forged = f.forge(&m, &tree, &[&head, &series]);
    f.git(&["update-ref", "refs/arf/candidates/1.1-arf-1", &forged]);
    f.ok(&["verify", "--candidate", "1.1-arf-1"]);

    let g = good();
    let readme = g.f.show(&g.m, "ARF-README.md").unwrap();
    let wrong = readme.replace("2 patches,", "2 patch,");
    assert_ne!(wrong, readme);
    g.caught(
        &g.with_files(&[("ARF-README.md", Some(&wrong))]),
        "changelog",
    );
}

#[test]
fn a_tree_that_is_not_the_series() {
    let g = good();
    g.caught(
        &g.with_files(&[("src/b.txt", Some("sneaked in\n"))]),
        "tree",
    );
    g.caught(&g.with_files(&[("patch.txt", None)]), "tree");
}

#[test]
fn owned_files_the_change_log_and_the_agents_file() {
    let g = good();
    g.caught(
        &g.with_files(&[(".github/workflows/arf-ci.yml", Some("other\n"))]),
        "owned",
    );
    g.caught(&g.with_files(&[("arf/more", Some("x\n"))]), "owned");
    let readme = g.f.show(&g.m, "ARF-README.md").unwrap();
    let extra = format!("{readme}and more\n");
    g.caught(
        &g.with_files(&[("ARF-README.md", Some(&extra))]),
        "changelog",
    );
    let old = g.f.show(&g.head, "ARF-README.md").unwrap();
    g.caught(&g.with_files(&[("ARF-README.md", Some(&old))]), "changelog");
    g.caught(
        &g.with_files(&[("AGENTS.md", Some("rewritten\n"))]),
        "agents",
    );
    g.caught(&g.with_files(&[("AGENTS.md", None)]), "agents");
}

#[test]
fn parents() {
    let g = good();
    let tree = g.f.git(&["rev-parse", &format!("{}^{{tree}}", g.m)]);
    g.caught(&g.f.forge(&g.m, &tree, &[&g.head]), "parents");

    // A series with a merge in it.
    let series_tree = g.f.git(&["rev-parse", &format!("{}^{{tree}}", g.series)]);
    let base = g.f.git(&["rev-parse", "arf/upstream/1.1^{commit}"]);
    let merge = g.f.forge(&g.m, &series_tree, &[&g.series, &base]);
    g.caught(&g.f.forge(&g.m, &tree, &[&g.head, &merge]), "series-linear");

    // A series that reaches into the fork's files.
    let owning_tree = g.f.altered_tree(&g.series, &[("arf/x", Some("x\n"))]);
    let owning = g.f.forge(&g.m, &owning_tree, &[&g.series]);
    g.caught(&g.f.forge(&g.m, &tree, &[&g.head, &owning]), "series-owned");

    // A first parent that was never the head of the line.
    let head_tree = g.f.git(&["rev-parse", &format!("{}^{{tree}}", g.head)]);
    let side = g.f.forge(&g.m, &head_tree, &[&g.head]);
    g.caught(&g.f.forge(&g.m, &tree, &[&side, &g.series]), "first-parent");
    // And one that is no commit of the fork at all.
    g.caught(&g.f.forge(&g.m, &tree, &[&base, &g.series]), "first-parent");
}

#[test]
fn line_heads() {
    let g = good();
    g.f.publish("1.1-arf-1");
    g.f.git(&["checkout", "-q", "-B", "main", "origin/main"]);
    commit(
        &g.f.fork,
        &[("arf/notes", "ours\n"), ("AGENTS.md", "new instructions\n")],
        "Change our own files",
    );
    g.f.git(&["push", "-q", "origin", "main"]);
    g.f.ok(&["verify", "--all"]);

    commit(
        &g.f.fork,
        &[("src/b.txt", "by hand\n")],
        "Change upstream's file on the line",
    );
    g.f.git(&["push", "-q", "origin", "main"]);
    let run = g.f.exits(6, &["verify", "--all"]);
    assert!(
        run.err.contains("head: main:") && run.err.contains("src/b.txt"),
        "{}",
        run.err
    );

    // A release built on such a head is caught too.
    g.f.upstream_has("stable", "1.2", &[("VERSION", "1.2\n")]);
    g.f.candidate("1.2");
    let run = g.f.exits(6, &["verify", "--candidate", "1.2-arf-1"]);
    assert!(run.err.contains("first-parent: 1.2-arf-1:"), "{}", run.err);
}

#[test]
fn a_release_tag_off_the_lines() {
    let g = good();
    g.f.git(&[
        "push",
        "-q",
        "origin",
        &format!("{}:refs/tags/1.1-arf-1", g.m),
    ]);
    let run = g.f.exits(6, &["verify", "--release", "1.1-arf-1"]);
    assert!(
        run.err
            .contains("stray: 1.1-arf-1: not on the first-parent chain"),
        "{}",
        run.err
    );
    git_in(&g.f.remote, &["update-ref", "-d", "refs/tags/1.1-arf-1"]);
    g.f.exits(2, &["verify", "--release", "1.1-arf-1"]);
}
