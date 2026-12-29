//! The text of `--note`. It goes into a public change log and later into pull requests, so
//! nothing that could be read as a link, a mention or markup is let through.

use crate::error::{Error, Result};
use regex::Regex;

const LIMIT: usize = 300;

/// Refuse a note that is not one plain line.
pub fn check(note: &str) -> Result<()> {
    let bad = |why: String| Err(Error::Usage(format!("--note {why}")));
    if note.trim().is_empty() {
        return bad("is empty".into());
    }
    // A combining mark is part of the letter before it, as in a decomposed accented letter.
    let allowed = Regex::new(r"^(?:\p{L}\p{M}*|[0-9 .,;:()\-_/'+=])*")
        .map_err(|e| Error::Other(e.to_string()))?;
    let good = allowed.find(note).map_or(0, |m| m.end());
    if let Some(wrong) = note[good..].chars().next() {
        return bad(format!(
            "may not hold {wrong:?} (character {}): one line of letters, digits, spaces and \
             . , ; : ( ) - _ / ' + =",
            note[..good].chars().count() + 1
        ));
    }
    let length = note.chars().count();
    if length > LIMIT {
        return bad(format!("is {length} characters long, {LIMIT} are allowed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(note: &str) -> String {
        match check(note) {
            Err(e @ Error::Usage(_)) => e.to_string(),
            other => panic!("{note:?}: expected a usage error, got {other:?}"),
        }
    }

    #[test]
    fn plain_text_in_any_language_passes() {
        for note in [
            "rebuilt for libfoo 2.1; see (bug 7): a-b_c/d, it's x+y=z.",
            "Ren\u{e9} \u{fc}ber \u{4e2d}\u{6587}",
            "Rene\u{301}",
        ] {
            check(note).unwrap();
        }
        check(&"\u{e9}".repeat(LIMIT)).unwrap();
    }

    #[test]
    fn the_first_other_character_is_named_with_its_position() {
        for (note, wrong) in [
            ("ab@x", "'@' (character 3)"),
            ("ab#1", "'#' (character 3)"),
            ("ab`c`", "'`' (character 3)"),
            ("ab[c](d)", "'[' (character 3)"),
            ("ab<c>", "'<' (character 3)"),
            ("ab\ncd", "'\\n' (character 3)"),
            ("ab\tcd", "'\\t' (character 3)"),
            ("\u{e9}\u{e9}@", "'@' (character 3)"),
            ("\u{301}a", "(character 1)"),
            ("a \u{301}", "(character 3)"),
            ("ab\u{2160}", "(character 3)"),
            ("ab\u{663}", "(character 3)"),
            ("ab*#", "'*' (character 3)"),
        ] {
            let message = refused(note);
            assert!(message.contains(wrong), "{note:?}: {message}");
        }
    }

    #[test]
    fn empty_and_too_long_are_refused() {
        assert!(refused("   ").contains("empty"));
        assert!(refused(&"a".repeat(LIMIT + 1)).contains("301"));
    }
}
