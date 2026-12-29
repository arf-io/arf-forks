//! Text from outside, made harmless to show and to store.

use regex::Regex;
use std::sync::OnceLock;

/// What looks like a credential. GitHub masks its secrets in logs; this is for what it did not
/// know to be one.
fn credential() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(concat!(
            r"gh[pousr]_[A-Za-z0-9]{16,}",
            r"|github_pat_[A-Za-z0-9_]{20,}",
            r"|sk-ant-[A-Za-z0-9_-]{16,}",
            r"|AKIA[A-Z0-9]{16}",
            r"|(?i:authorization:\s*(basic|bearer|token)\s+)[A-Za-z0-9+/=_.-]{8,}",
        ))
        .expect("a fixed pattern")
    })
}

/// The password of an address with one in it: `scheme://user:password@host`.
fn address() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"([A-Za-z][A-Za-z0-9+.-]*://)[^\s/:@]*:[^\s/]*@").expect("a fixed pattern")
    })
}

/// The lines that open and close a private key in PEM form.
fn key_marks() -> &'static (Regex, Regex, Regex) {
    static PATTERN: OnceLock<(Regex, Regex, Regex)> = OnceLock::new();
    PATTERN.get_or_init(|| {
        let mark = |end: &str| format!("-----{end} [A-Z0-9 ]*PRIVATE KEY[A-Z0-9 ]*-----");
        let fixed = |p: String| Regex::new(&p).expect("a fixed pattern");
        (
            fixed(mark("BEGIN")),
            fixed(mark("END")),
            // Both on one line, as a key is written in JSON.
            fixed(format!("{}.*?{}", mark("BEGIN"), mark("END"))),
        )
    })
}

/// The most lines taken for one key.
const KEY_LINES: usize = 200;

/// Whether a line may be part of a key's body. A log puts a time before it.
fn key_material(line: &str) -> bool {
    let last = line.split_whitespace().next_back().unwrap_or_default();
    last.is_empty()
        || line.contains("Proc-Type:")
        || line.contains("DEK-Info:")
        || (last.len() >= 16
            && last
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)))
}

/// Without private keys, also one of which the log holds only the beginning or the end.
fn without_keys(text: &str) -> String {
    if !text.contains("PRIVATE KEY") {
        return text.into();
    }
    let (begin, end, whole) = key_marks();
    let text = whole.replace_all(text, "[redacted]");
    let mut lines = text.split('\n').peekable();
    let mut out: Vec<String> = Vec::new();
    while let Some(line) = lines.next() {
        if let Some(start) = begin.find(line) {
            let mut kept = format!("{}[redacted]", &line[..start.start()]);
            let close = lines.clone().take(KEY_LINES).position(|l| end.is_match(l));
            match close {
                Some(n) => {
                    if let Some(last) = lines.nth(n) {
                        kept.extend(end.find(last).map(|e| &last[e.end()..]));
                    }
                }
                None => while lines.next_if(|l| key_material(l)).is_some() {},
            }
            out.push(kept);
        } else if let Some(stop) = end.find(line) {
            // The beginning is gone: the line before is the key's last, and what looks like
            // a key before that is its body.
            out.pop();
            while out.last().is_some_and(|l| key_material(l)) {
                out.pop();
            }
            out.push(format!("[redacted]{}", &line[stop.end()..]));
        } else {
            out.push(line.into());
        }
    }
    out.join("\n")
}

pub fn redact(text: &str) -> String {
    let text = without_keys(text);
    let text = address().replace_all(&text, "${1}[redacted]@");
    credential().replace_all(&text, "[redacted]").into_owned()
}

/// Terminal escape sequences.
fn escapes() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"\x1b(\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b\n]*(\x07|\x1b\\)?|.)?")
            .expect("a fixed pattern")
    })
}

/// Marks that change the order or visibility of what is shown.
fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
            // The tag characters: whole sentences that nobody sees.
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// Lines of text without anything a terminal acts on: newline and tab are the only control
/// characters left. Credentials are taken out.
pub fn block(text: &str) -> String {
    let text = escapes().replace_all(text, "");
    let clean: String = text
        .replace("\r\n", "\n")
        .chars()
        .map(|c| if c == '\r' { '\n' } else { c })
        .filter(|&c| c == '\n' || c == '\t' || !(c.is_control() || hidden(c)))
        .collect();
    redact(&clean)
}

/// The same on one line and no longer than `limit` characters.
pub fn one_line(text: &str, limit: usize) -> String {
    let flat: String = block(text)
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    if flat.chars().count() <= limit {
        flat
    } else {
        flat.chars().take(limit).chain("...".chars()).collect()
    }
}

/// The last `limit` bytes of a text, beginning on a character boundary.
pub fn tail(text: &str, limit: usize) -> &str {
    let mut from = text.len().saturating_sub(limit);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    &text[from..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_that_drives_a_terminal_is_left() {
        let text = "a\x1b[31mred\x1b[0m\x1b]0;title\x07\u{202e}b\x00\x07\r\nc\rd";
        assert_eq!(block(text), "aredb\nc\nd");
        assert_eq!(one_line("a\nb\tc", 10), "a b c");
    }

    #[test]
    fn an_escape_without_its_end_takes_no_further_line() {
        let text = "a \x1b]0;x\nerror: it broke\n\x1b]8;;y\nand more";
        assert_eq!(block(text), "a \nerror: it broke\n\nand more");
    }

    #[test]
    fn invisible_characters_are_taken_out() {
        for hidden in [
            '\u{ad}',
            '\u{61c}',
            '\u{180e}',
            '\u{e0000}',
            '\u{e0049}',
            '\u{e007f}',
        ] {
            let text = format!("a{hidden}b");
            assert_eq!(block(&text), "ab", "U+{:04X}", u32::from(hidden));
        }
        assert_eq!(block("\u{ac}\u{ae}\u{e0080}"), "\u{ac}\u{ae}\u{e0080}");
    }

    #[test]
    fn credentials_are_taken_out() {
        // Made here, in two parts: nothing shaped like a credential is stored.
        for (head, rest) in [
            ("ghp_", "0123456789abcdefghijABCDEFGHIJ012345"),
            ("ghs_", "0123456789abcdefghij"),
            ("github_pat_", "0123456789abcdefghijABCDEF"),
            ("sk-ant-", "api03-0123456789abcdefghij"),
            ("AUTHORIZATION: basic ", "eC1hY2Nlc3M6c2VjcmV0"),
        ] {
            let secret = format!("{head}{rest}");
            let shown = block(&format!("x {secret} y"));
            assert_eq!(shown, "x [redacted] y", "{secret}");
        }
        assert_eq!(block("ghp_short"), "ghp_short");
    }

    /// The repository's own files, as git lists them.
    fn tracked() -> Vec<std::path::PathBuf> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let listed = std::process::Command::new("git")
            .args(["ls-files", "-z"])
            .current_dir(root)
            .output()
            .expect("git is there");
        assert!(listed.status.success(), "git lists the files");
        listed
            .stdout
            .split(|b| *b == 0)
            .filter(|name| !name.is_empty())
            .map(|name| root.join(String::from_utf8_lossy(name).as_ref()))
            .collect()
    }

    /// What of `text` is shaped like a credential, by this program's own measure.
    fn shaped(text: &str) -> Vec<&str> {
        credential().find_iter(text).map(|m| m.as_str()).collect()
    }

    #[test]
    fn nothing_stored_is_shaped_like_a_credential() {
        let files = tracked();
        assert!(files.len() > 50, "{} files", files.len());
        let mut read = 0;
        for file in files {
            // a file removed from the work tree, or one that is no text, has nothing to say
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            read += 1;
            assert_eq!(shaped(&text), [""; 0], "{}", file.display());
        }
        assert!(read > 50, "{read} files read");
    }

    #[test]
    fn the_look_for_stored_credentials_sees_one() {
        let made = format!("gho_{}", "A1".repeat(10));
        assert_eq!(shaped(&format!("token: {made}\n")), [made.as_str()]);
        assert_eq!(
            shaped("gho_ and ghp_short, and a word: authorization"),
            [""; 0]
        );
    }

    /// A private key as a log may hold it, made here: none is stored.
    fn key(part: &str) -> (String, String) {
        let mark = |end: &str| format!("-----{end} {part}PRIVATE KEY-----");
        (mark("BEGIN"), mark("END"))
    }

    const BODY: &str = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWY";

    #[test]
    fn private_keys_are_taken_out() {
        let stamp = "2026-12-20T10:00:01Z";
        for kind in ["", "RSA ", "OPENSSH ", "ENCRYPTED "] {
            let (begin, end) = key(kind);
            let whole = format!(
                "before\n{stamp} {begin}\n{stamp} {BODY}\n{stamp} Zm9v\n{stamp} {end}\nafter"
            );
            let shown = block(&whole);
            assert!(
                !shown.contains("QUJD") && !shown.contains("Zm9v"),
                "{shown}"
            );
            assert!(
                shown.starts_with("before\n") && shown.ends_with("\nafter"),
                "{shown}"
            );
            // Its beginning cut off.
            let shown = block(&format!(
                "{stamp} {BODY}\n{stamp} {BODY}\n{stamp} Zm9v\n{end}\nafter"
            ));
            assert!(
                !shown.contains("QUJD") && !shown.contains("Zm9v"),
                "{shown}"
            );
            assert!(shown.ends_with("\nafter"), "{shown}");
            // Its end missing.
            let shown = block(&format!("{begin}\n{stamp} {BODY}\nerror: it broke"));
            assert!(!shown.contains("QUJD"), "{shown}");
            assert!(shown.ends_with("error: it broke"), "{shown}");
            // Written on one line, as in JSON.
            let shown = block(&format!("k=\"{begin}\\n{BODY}\\n{end}\\n\" ok"));
            assert!(
                !shown.contains("QUJD") && shown.ends_with("\" ok"),
                "{shown}"
            );
        }
        let public = "-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----";
        assert_eq!(block(public), public);
    }

    #[test]
    fn a_password_in_an_address_is_taken_out() {
        for (from, to) in [
            (
                "fatal: https://someone:pa55word@host.example/x.git",
                "fatal: https://[redacted]@host.example/x.git",
            ),
            (
                "redis://:pa55word@10.0.0.1:6379",
                "redis://[redacted]@10.0.0.1:6379",
            ),
            (
                "git+ssh://u:p@ss@host.example",
                "git+ssh://[redacted]@host.example",
            ),
        ] {
            assert_eq!(block(from), to);
        }
        for plain in [
            "https://host.example:8080/path@v1",
            "https://someone@host.example/x",
            "see https://host.example: mail a@b.example",
        ] {
            assert_eq!(block(plain), plain);
        }
    }

    #[test]
    fn a_tail_begins_on_a_character() {
        let text = "ab\u{e9}\u{20ac}cd";
        for limit in 0..=text.len() + 1 {
            let kept = tail(text, limit);
            assert!(kept.len() <= limit && text.ends_with(kept), "{limit}");
        }
        assert_eq!(tail(text, 4), "cd");
        assert_eq!(tail(text, 5), "\u{20ac}cd");
    }
}
