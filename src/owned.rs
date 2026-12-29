//! The path patterns of the files a fork owns.

/// An exact file, a folder (trailing `/`), with `*` standing for any part of one component.
#[derive(Debug, Clone, Default)]
pub struct Owned {
    patterns: Vec<String>,
}

impl Owned {
    pub fn new(patterns: Vec<String>) -> Result<Self, String> {
        for pattern in &patterns {
            let body = pattern.strip_suffix('/').unwrap_or(pattern);
            if body.split('/').any(|part| matches!(part, "" | "." | "..")) {
                return Err(format!(
                    "owned path pattern {pattern:?} is not a relative path"
                ));
            }
        }
        Ok(Owned { patterns })
    }

    /// The patterns as the settings write them.
    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }

    pub fn matches(&self, path: &[u8]) -> bool {
        let parts: Vec<&[u8]> = path.split(|&b| b == b'/').collect();
        self.patterns.iter().any(|pattern| {
            let folder = pattern.ends_with('/');
            let wanted: Vec<&str> = pattern.trim_end_matches('/').split('/').collect();
            let fits = if folder {
                parts.len() > wanted.len()
            } else {
                parts.len() == wanted.len()
            };
            fits && wanted
                .iter()
                .zip(&parts)
                .all(|(w, part)| component(w.as_bytes(), part))
        })
    }
}

fn component(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len()).any(|i| component(rest, &text[i..])),
        Some((c, rest)) => text.first() == Some(c) && component(rest, &text[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_folders_and_stars() {
        let owned = Owned::new(
            ["ARF-README.md", "arf/", ".github/workflows/arf-*.yml"]
                .map(String::from)
                .to_vec(),
        )
        .unwrap();
        for yes in [
            "ARF-README.md",
            "arf/fork.toml",
            "arf/a/b",
            ".github/workflows/arf-ci.yml",
            ".github/workflows/arf-.yml",
        ] {
            assert!(owned.matches(yes.as_bytes()), "{yes}");
        }
        for no in [
            "docs/ARF-README.md",
            "arf",
            "arfx/a",
            ".github/workflows/ci.yml",
            ".github/workflows/arf-ci.yaml",
            ".github/workflows/arf-a/b.yml",
        ] {
            assert!(!owned.matches(no.as_bytes()), "{no}");
        }
    }

    #[test]
    fn patterns_that_leave_the_tree_are_refused() {
        for bad in ["", "/etc/x", "a/../b", "a//b", "./a"] {
            assert!(Owned::new(vec![bad.to_string()]).is_err(), "{bad:?}");
        }
    }
}
