//! `arf/fork.toml`, the fork's own configuration.

use crate::error::{Error, Result};
use crate::owned::Owned;
use regex::Regex;
use serde::Deserialize;
use std::collections::BTreeMap;

/// Where a fork keeps its configuration.
pub const PATH: &str = "arf/fork.toml";
/// The owned file that holds the change log.
pub const README: &str = "ARF-README.md";
pub const AGENTS: &str = "AGENTS.md";
pub const AGENTS_OVERRIDE: &str = "AGENTS-override.md";
/// Set to `1`, `upstream.url` may also be a folder or a `file://` address. For tests.
const ALLOW_LOCAL: &str = "ARF_FORKS_ALLOW_LOCAL_UPSTREAM";

pub fn local_upstream_allowed() -> bool {
    std::env::var_os(ALLOW_LOCAL).is_some_and(|v| v == "1")
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    fork: ForkSection,
    upstream: UpstreamSection,
    lines: Lines,
    identity: Identity,
    owned: OwnedSection,
    #[serde(default)]
    release: ReleaseSection,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ForkSection {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpstreamSection {
    url: String,
    tags: String,
    series: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lines {
    pub main: String,
    pub next: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

impl Identity {
    /// Whether a name and e-mail of a commit are this identity as git writes it.
    pub fn is(&self, name: &[u8], email: &[u8]) -> bool {
        as_git_writes(&self.name) == name && as_git_writes(&self.email) == email
    }
}

/// Git drops `<`, `>` and newlines from a name or e-mail, and blanks and punctuation from
/// both ends: `Example Inc.` is written as `Example Inc`.
fn as_git_writes(text: &str) -> Vec<u8> {
    let crud = |c: char| c <= ' ' || ".,:;<>\"\\'".contains(c);
    text.trim_matches(crud)
        .bytes()
        .filter(|b| !matches!(b, b'<' | b'>' | b'\n'))
        .collect()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnedSection {
    paths: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseSection {
    #[serde(default)]
    first_build: BTreeMap<String, u64>,
}

#[derive(Debug)]
pub struct Config {
    pub name: String,
    pub url: String,
    pub lines: Lines,
    pub identity: Identity,
    pub owned: Owned,
    pub first_build: BTreeMap<String, u64>,
    tags: Regex,
    series: Regex,
}

impl Config {
    pub fn parse(text: &[u8]) -> Result<Self> {
        Self::parse_with(text, local_upstream_allowed())
    }

    fn parse_with(text: &[u8], local: bool) -> Result<Self> {
        let bad = |m: String| Error::Config(format!("{PATH}: {m}"));
        let text = std::str::from_utf8(text).map_err(|_| bad("not UTF-8".into()))?;
        let file: File = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
        // The whole name has to match, not a part of it.
        let tags = Regex::new(&format!("^(?:{})$", file.upstream.tags))
            .map_err(|e| bad(format!("upstream.tags: {e}")))?;
        // Searched in the name as written: a pattern that anchors only the start is meant to.
        let series =
            Regex::new(&file.upstream.series).map_err(|e| bad(format!("upstream.series: {e}")))?;
        if series.captures_len() != 2 {
            return Err(bad(
                "upstream.series must have exactly one capture group".into()
            ));
        }
        let owned = Owned::new(file.owned.paths).map_err(|m| bad(format!("owned.paths: {m}")))?;
        for needed in [PATH, README] {
            if !owned.matches(needed.as_bytes()) {
                return Err(bad(format!("owned.paths must cover {needed}")));
            }
        }
        for agents in [AGENTS, AGENTS_OVERRIDE] {
            if owned.matches(agents.as_bytes()) {
                return Err(bad(format!(
                    "owned.paths must not cover {agents}: its place is decided per release"
                )));
            }
        }
        if file.lines.main == file.lines.next {
            return Err(bad("lines.main and lines.next must differ".into()));
        }
        for (key, value) in [
            ("identity.name", &file.identity.name),
            ("identity.email", &file.identity.email),
            ("lines.main", &file.lines.main),
            ("lines.next", &file.lines.next),
            ("upstream.url", &file.upstream.url),
        ] {
            if value.trim().is_empty() || value.starts_with('-') {
                return Err(bad(format!("{key} is empty or starts with '-'")));
            }
        }
        let url = &file.upstream.url;
        let https = url.strip_prefix("https://").is_some_and(|r| !r.is_empty());
        if !https && !(local && (url.starts_with("file://") || url.starts_with('/'))) {
            return Err(bad(format!("upstream.url must begin with https://: {url}")));
        }
        Ok(Config {
            name: file.fork.name,
            url: file.upstream.url,
            lines: file.lines,
            identity: file.identity,
            owned,
            first_build: file.release.first_build,
            tags,
            series,
        })
    }

    /// Whether a tag name is one of upstream's releases. Our own release tags never are.
    pub fn is_upstream_tag(&self, name: &str) -> bool {
        self.tags.is_match(name) && !is_release_form(name)
    }

    /// The series key of an upstream tag: what the group of `upstream.series` captures.
    pub fn series_key<'a>(&self, tag: &'a str) -> Result<&'a str> {
        self.series
            .captures(tag)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .ok_or_else(|| {
                Error::Config(format!(
                    "{PATH}: tag {tag} matches upstream.tags but not upstream.series"
                ))
            })
    }
}

/// Whether a name ends in `-arf-<digits>`, as the releases of a fork do.
pub fn is_release_form(name: &str) -> bool {
    name.rsplit_once("-arf-")
        .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Split `<T>-arf-<N>` into `T` and `N`.
pub fn parse_release(name: &str) -> Option<(&str, u64)> {
    let (tag, build) = name.rsplit_once("-arf-")?;
    if tag.is_empty() || build.starts_with('0') || !build.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((tag, build.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[fork]
name = "mutter"
[upstream]
url = "https://example.org/mutter.git"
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
"#;

    fn refused(text: &str) -> String {
        match Config::parse(text.as_bytes()) {
            Err(e @ Error::Config(_)) => e.to_string(),
            other => panic!("expected a configuration error, got {other:?}"),
        }
    }

    #[test]
    fn a_good_file() {
        let config = Config::parse(GOOD.as_bytes()).unwrap();
        assert_eq!(config.name, "mutter");
        assert_eq!(config.first_build["51.2"], 8);
        for yes in ["51.2", "52.alpha", "52.rc.1"] {
            assert!(config.is_upstream_tag(yes), "{yes}");
        }
        for no in ["v51.2", "51.2-arf-1", "51.2x", "x51.2"] {
            assert!(!config.is_upstream_tag(no), "{no}");
        }
    }

    #[test]
    fn unknown_keys_are_named() {
        let text = GOOD.replace("name = \"mutter\"", "name = \"mutter\"\nnmae = 1");
        assert!(refused(&text).contains("nmae"));
        let text = GOOD.replace("[release.first_build]", "[release.first_biuld]");
        assert!(refused(&text).contains("first_biuld"));
        let text = format!("{GOOD}\n[extra]\n");
        assert!(refused(&text).contains("extra"));
    }

    #[test]
    fn a_bad_pattern_and_a_missing_section() {
        let text = GOOD.replace(r"'^\d+\.(alpha|beta|rc|\d+)(\.\d+)*$'", "'('");
        assert!(refused(&text).contains("upstream.tags"));
        let text = GOOD.replace(
            "[identity]\nname = \"Some Name\"\nemail = \"name@example.org\"\n",
            "",
        );
        assert!(refused(&text).contains("identity"));
    }

    #[test]
    fn the_series_key_is_what_the_one_group_captures() {
        let config = Config::parse(GOOD.as_bytes()).unwrap();
        for (tag, key) in [("51.2", "51"), ("52.alpha", "52"), ("52.0", "52")] {
            assert_eq!(config.series_key(tag).unwrap(), key, "{tag}");
        }
        let gtk = GOOD.replace(r"series = '^(\d+)\.'", r"series = '^(\d+\.\d+)\.'");
        let gtk = Config::parse(gtk.as_bytes()).unwrap();
        assert_eq!(gtk.series_key("4.22.1").unwrap(), "4.22");
        let error = gtk.series_key("52.alpha").unwrap_err();
        assert!(matches!(error, Error::Config(_)));
        assert!(error.to_string().contains("52.alpha"), "{error}");
    }

    #[test]
    fn the_series_pattern_is_required_and_has_one_group() {
        let line = "series = '^(\\d+)\\.'\n";
        assert!(GOOD.contains(line));
        assert!(refused(&GOOD.replace(line, "")).contains("series"));
        for wrong in [r"'^\d+\.'", r"'^(\d+)\.(\d+)'", "'('"] {
            let text = GOOD.replace(line, &format!("series = {wrong}\n"));
            assert!(refused(&text).contains("series"), "{wrong}");
        }
    }

    #[test]
    fn owned_paths_must_hold_the_fork_files_and_leave_the_agents_file() {
        assert!(refused(&GOOD.replace("\"arf/\", ", "")).contains("arf/fork.toml"));
        let text = GOOD.replace("\"arf/\", ", "\"arf/\", \"AGENTS*\", ");
        assert!(refused(&text).contains("AGENTS"));
    }

    #[test]
    fn an_identity_is_compared_as_git_writes_it() {
        let identity = Identity {
            name: "Example Inc.".into(),
            email: "a@example.org".into(),
        };
        assert!(identity.is(b"Example Inc", b"a@example.org"));
        assert!(!identity.is(b"Example", b"a@example.org"));
        assert!(!identity.is(b"Example Inc", b"b@example.org"));
    }

    #[test]
    fn what_looks_like_a_release_is_no_upstream_tag() {
        let text = GOOD.replace(r"'^\d+\.(alpha|beta|rc|\d+)(\.\d+)*$'", "'.*'");
        let config = Config::parse(text.as_bytes()).unwrap();
        for name in ["51.3-arf-1", "51.3-arf-01", "-arf-7"] {
            assert!(
                is_release_form(name) && !config.is_upstream_tag(name),
                "{name}"
            );
        }
        for name in ["51.3", "51.3-arf-", "51.3-arf-x", "arf-1"] {
            assert!(
                !is_release_form(name) && config.is_upstream_tag(name),
                "{name}"
            );
        }
    }

    #[test]
    fn the_upstream_address_is_https_unless_local_ones_are_allowed() {
        let with = |url: &str| GOOD.replace("https://example.org/mutter.git", url);
        for (url, plain, local) in [
            ("https://example.org/x.git", true, true),
            ("/srv/x.git", false, true),
            ("file:///srv/x.git", false, true),
            ("ssh://git@example.org/x.git", false, false),
            ("git://example.org/x.git", false, false),
            ("git@example.org:x.git", false, false),
            ("http://example.org/x.git", false, false),
            ("HTTPS://example.org/x.git", false, false),
            ("https://", false, false),
            ("ext::sh -c true", false, false),
            ("../x.git", false, false),
        ] {
            let text = with(url);
            for (allowed, expected) in [(false, plain), (true, local)] {
                let got = Config::parse_with(text.as_bytes(), allowed);
                assert_eq!(got.is_ok(), expected, "{url} {allowed}: {got:?}");
            }
        }
    }

    #[test]
    fn release_names() {
        assert_eq!(parse_release("51.2-arf-8"), Some(("51.2", 8)));
        assert_eq!(parse_release("v0.1.16-arf-12"), Some(("v0.1.16", 12)));
        for no in [
            "51.2",
            "51.2-arf-0",
            "51.2-arf-01",
            "-arf-1",
            "51.2-arf-x",
            "51.2-arf-",
        ] {
            assert_eq!(parse_release(no), None, "{no}");
        }
    }
}
