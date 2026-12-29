//! Show the series of a release.

use crate::config::Config;
use crate::error::{Error, Result};
use crate::model::{Fork, Releases};
use crate::release::series_base;
use crate::report::short;

/// The range `T..M^2` of a release, as two commits.
fn range(
    fork: &Fork,
    config: &Config,
    releases: &Releases,
    name: &str,
) -> Result<(String, String)> {
    let release = releases.get(name)?;
    let base = series_base(fork, config, release)?;
    let series = fork
        .git
        .commit_id(&format!("{}^2", release.commit))?
        .ok_or_else(|| Error::Verify(vec![format!("parents: {name} is no release commit")]))?;
    Ok((base, series))
}

/// The series of `name`, one commit a line; with `other`, how it differs from that one's.
pub fn series(fork: &Fork, config: &Config, name: &str, other: Option<&str>) -> Result<String> {
    let releases = fork.releases(config)?;
    let (base, head) = range(fork, config, &releases, name)?;
    if let Some(other) = other {
        let (other_base, other_head) = range(fork, config, &releases, other)?;
        let mut out = fork.git.text(&[
            "range-diff",
            "--no-color",
            "--end-of-options",
            &format!("{other_base}..{other_head}"),
            &format!("{base}..{head}"),
        ])?;
        out.push('\n');
        return Ok(out);
    }
    let mut out = String::new();
    for (index, commit) in fork.series(&base, &head)?.iter().enumerate() {
        let subject = fork.git.commit(commit)?.subject();
        out.push_str(&format!("{} {} {subject}\n", index + 1, short(commit)));
    }
    Ok(out)
}
