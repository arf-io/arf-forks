//! What the program says of itself.

use crate::fixture::Fixture;

#[test]
fn the_version_names_the_commit_it_was_built_from() {
    let f = Fixture::new();
    for flag in ["--version", "-V"] {
        // It needs no repository to say so.
        let run = f.arf_in(&f.root, &[flag]);
        assert_eq!(run.code, 0, "{}{}", run.out, run.err);
        let commit = run
            .out
            .strip_prefix(concat!("arf-forks ", env!("CARGO_PKG_VERSION"), " ("))
            .and_then(|rest| rest.strip_suffix(")\n"))
            .unwrap_or_else(|| panic!("{:?}", run.out));
        let id = commit.strip_suffix("-dirty").unwrap_or(commit);
        let hex = id.len() >= 7 && id.bytes().all(|b| b.is_ascii_hexdigit());
        assert!(hex || commit == "unknown", "{commit}");
    }
    assert!(f.ok(&["--help"]).out.contains("--version"));
}
