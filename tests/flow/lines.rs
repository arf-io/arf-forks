//! Which line a new upstream tag belongs to: the series key decides.

use crate::fixture::{commit, git_in, Fixture};
use serde_json::{json, Value};

fn planned(f: &Fixture) -> Value {
    serde_json::from_str(&f.ok(&["plan", "--json", "--all"]).out).unwrap()
}

/// Upstream tags 2.0 on its development branch, goes on there to 3.alpha, and cuts a stable
/// branch after 2.0 for 2.1. `main` ships 2.0.
fn gnome_like() -> Fixture {
    let f = Fixture::adopted();
    f.upstream_has("main", "2.0", &[("VERSION", "2.0\n")]);
    f.ok(&["candidate", "--tag", "2.0", "--line", "main"]);
    f.publish("2.0-arf-1");
    git_in(&f.upstream, &["branch", "two", "main"]);
    f.upstream_has("two", "2.1", &[("VERSION", "2.1\n")]);
    f.upstream_has("main", "3.alpha", &[("src/b.txt", "three\n")]);
    f
}

#[test]
fn a_development_tag_that_descends_from_the_shipped_one_goes_to_next() {
    let f = gnome_like();
    let entry = |tag: &str, line: &str| {
        json!({"tag": tag, "line": line, "release": format!("{tag}-arf-1"),
               "previous": "2.0-arf-1"})
    };
    assert_eq!(
        planned(&f),
        json!([entry("2.1", "main"), entry("3.alpha", "next")])
    );
}

#[test]
fn a_tag_of_the_shipped_series_that_does_not_descend_from_it_is_refused() {
    let f = Fixture::adopted();
    // Cut before 1.0, numbered after it.
    f.upstream_has("old", "1.5", &[("VERSION", "1.5\n")]);
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    let shipped = f.git(&["rev-parse", "arf/upstream/1.0^{commit}"]);
    let refused = f.git(&["rev-parse", "arf/upstream/1.5^{commit}"]);
    let named = |text: &str| {
        for part in ["not-a-continuation", "1.5", "1.0", &refused, &shipped] {
            assert!(text.contains(part), "{part}: {text}");
        }
    };

    let (code, report) = f.report(&["candidate", "--tag", "1.5"]);
    assert_eq!(code, 2, "{report:#}");
    assert_eq!(report["failure"]["kind"], "not-a-continuation");
    named(report["failure"]["message"].as_str().unwrap());

    // The other tags are still listed, and this one never moves to next.
    let run = f.exits(2, &["plan", "--json", "--all"]);
    named(&run.err);
    let plan: Value = serde_json::from_str(&run.out).unwrap();
    assert_eq!(plan.as_array().unwrap().len(), 1, "{plan}");
    assert_eq!(plan[0]["tag"], "1.1");
    let run = f.exits(2, &["status"]);
    named(&run.err);
    assert!(run.out.contains("new 1.5 -> no line"), "{}", run.out);
    assert!(run.out.contains("new 1.1 -> line main"), "{}", run.out);

    // A person may still say where it goes.
    f.ok(&["candidate", "--tag", "1.5", "--line", "main"]);
}

#[test]
fn a_tag_without_a_series_key_is_a_configuration_error() {
    let f = Fixture::adopted();
    f.git(&["checkout", "-q", "main"]);
    let config = f
        .config()
        .replace(r"series = '^(\d+)\.'", r"series = '^(\d+)\.\d'");
    commit(&f.fork, &[("arf/fork.toml", &config)], "A narrow series");
    f.git(&["push", "-q", "origin", "main"]);
    f.upstream_has("main", "2.alpha", &[("src/b.txt", "alpha\n")]);
    for args in [
        &["status"][..],
        &["plan"],
        &["candidate", "--tag", "2.alpha"],
        &["candidate", "--tag", "2.alpha", "--line", "next"],
    ] {
        let run = f.arf(args);
        assert_eq!(run.code, 2, "{args:?}\n{}{}", run.out, run.err);
        let text = format!("{}{}", run.out, run.err);
        assert!(
            text.contains("tag 2.alpha") && text.contains("upstream.series"),
            "{args:?}: {text}"
        );
    }
}
