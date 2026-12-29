//! Tells the program which commit it is built from.

use std::path::Path;
use std::process::Command;

fn main() {
    let source = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let commit = commit(Path::new(&source)).unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=ARF_FORKS_COMMIT={commit}");
}

/// Git's answer in `source`, about the repository there and no other.
fn git(source: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(name);
    }
    let out = command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(source)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    out.status.success().then(|| text.trim_end().to_string())
}

/// The short id of the checked out commit, with `-dirty` when the tree differs from it. `None`
/// without git, or where `source` is not the top of a checkout: an unpacked source inside some
/// other repository is not that repository's commit.
fn commit(source: &Path) -> Option<String> {
    for path in ["build.rs", "Cargo.toml", "Cargo.lock", "src", "tests"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let top = git(source, &["rev-parse", "--show-toplevel"])?;
    if Path::new(&top).canonicalize().ok()? != source.canonicalize().ok()? {
        return None;
    }
    // A commit or a checkout changes no source file; these it does change. Only those that
    // exist are named: a missing one would have the script run at every build.
    let branch = git(source, &["symbolic-ref", "-q", "HEAD"]);
    let watched = ["HEAD", "logs/HEAD", "index", "packed-refs"];
    for name in watched.into_iter().chain(branch.as_deref()) {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", name];
        if let Some(path) = git(source, &args).filter(|p| Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let id = git(source, &["rev-parse", "--short", "HEAD"])?;
    let changed = git(source, &["status", "--porcelain"])?;
    Some(if changed.is_empty() {
        id
    } else {
        format!("{id}-dirty")
    })
}
