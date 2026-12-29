//! Ordering of tag names, the same ordering as pacman's `vercmp`.

use std::cmp::Ordering;

#[derive(Debug, PartialEq, Eq)]
enum Run<'a> {
    Number(&'a str),
    Letters(&'a str),
}

fn runs(name: &str) -> Vec<Run<'_>> {
    let mut rest = name.strip_prefix('v').unwrap_or(name);
    let mut out = Vec::new();
    while let Some(first) = rest.chars().next() {
        let digits = first.is_ascii_digit();
        let letters = first.is_alphabetic();
        if !digits && !letters {
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let end = rest
            .find(|c: char| {
                if digits {
                    !c.is_ascii_digit()
                } else {
                    !c.is_alphabetic()
                }
            })
            .unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        out.push(if digits {
            Run::Number(run.trim_start_matches('0'))
        } else {
            Run::Letters(run)
        });
        rest = tail;
    }
    out
}

/// Compare two tag names. `Greater` means `a` is newer than `b`.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (a, b) = (runs(a), runs(b));
    for (x, y) in a.iter().zip(&b) {
        let order = match (x, y) {
            // Digits without leading zeros: the longer number is the larger one.
            (Run::Number(x), Run::Number(y)) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (Run::Letters(x), Run::Letters(y)) => x.cmp(y),
            (Run::Number(_), Run::Letters(_)) => Ordering::Greater,
            (Run::Letters(_), Run::Number(_)) => Ordering::Less,
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    let leftover = |run: &Run<'_>| match run {
        Run::Number(_) => Ordering::Greater,
        Run::Letters(_) => Ordering::Less,
    };
    if a.len() > b.len() {
        leftover(&a[b.len()])
    } else if b.len() > a.len() {
        leftover(&b[a.len()]).reverse()
    } else {
        Ordering::Equal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table() {
        use Ordering::{Equal, Greater, Less};
        let cases = [
            ("51.2", "51.3", Less),
            ("51.3", "52.alpha", Less),
            ("52.alpha", "52.beta", Less),
            ("52.beta", "52.rc", Less),
            ("52.rc", "52.0", Less),
            ("52.0", "52.1", Less),
            ("4.24.2", "4.25.0", Less),
            ("4.25.0", "4.25.1", Less),
            ("v0.1.16", "v0.1.17", Less),
            ("51.2", "51.2", Equal),
            ("v51.2", "51.2", Equal),
            ("50.8", "51.2", Less),
            ("1.9", "1.10", Less),
            ("1.09", "1.9", Equal),
            ("1.0", "1.0rc1", Greater),
            ("1.0", "1.0.1", Less),
            ("2.beta", "2.alpha", Greater),
            ("1_0", "1-0", Equal),
            ("99999999999999999999", "100000000000000000000", Less),
        ];
        for (a, b, want) in cases {
            assert_eq!(compare(a, b), want, "{a} against {b}");
            assert_eq!(compare(b, a), want.reverse(), "{b} against {a}");
        }
    }
}
