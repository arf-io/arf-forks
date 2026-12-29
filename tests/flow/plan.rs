//! The list of releases to attempt.

use crate::fixture::{commit, Fixture};
use serde_json::{json, Value};

fn planned(f: &Fixture, args: &[&str]) -> Value {
    let mut all = vec!["plan", "--json"];
    all.extend_from_slice(args);
    serde_json::from_str(&f.ok(&all).out).unwrap()
}

#[test]
fn nothing_to_do() {
    // With no newer tag.
    let f = Fixture::adopted();
    assert_eq!(planned(&f, &[]), json!([]));
    assert_eq!(planned(&f, &["--all"]), json!([]));
    f.exits(4, &["plan"]);
    // Before the first release there is nothing to plan from.
    let run = Fixture::new().exits(2, &["plan"]);
    assert!(run.err.contains("adopt"), "{}", run.err);
}

#[test]
fn the_newest_of_each_line_or_all_of_them_oldest_first() {
    let f = Fixture::adopted();
    f.upstream_has("stable", "1.10", &[("VERSION", "1.10\n")]);
    f.upstream_has("stable", "1.2", &[("VERSION", "1.2\n")]);
    f.upstream_has("main", "2.beta", &[("src/b.txt", "beta\n")]);
    f.upstream_has("main", "2.alpha", &[("src/b.txt", "alpha\n")]);
    let entry = |tag: &str, line: &str| {
        json!({"tag": tag, "line": line, "release": format!("{tag}-arf-1"),
               "previous": "1.0-arf-1"})
    };
    assert_eq!(
        planned(&f, &[]),
        json!([entry("1.10", "main"), entry("2.beta", "next")])
    );
    assert_eq!(
        planned(&f, &["--all"]),
        json!([
            entry("1.2", "main"),
            entry("1.10", "main"),
            entry("2.alpha", "next"),
            entry("2.beta", "next")
        ])
    );
    let text = f.ok(&["plan"]).out;
    assert!(
        text.contains("1.10 on main: 1.10-arf-1 from 1.0-arf-1"),
        "{text}"
    );
}

#[test]
fn the_release_name_has_the_floor_of_the_line() {
    let f = Fixture::adopted();
    f.git(&["checkout", "-q", "main"]);
    let config = format!("{}[release.first_build]\n\"1.1\" = 8\n", f.config());
    commit(&f.fork, &[("arf/fork.toml", &config)], "A floor for 1.1");
    f.git(&["push", "-q", "origin", "main"]);
    f.upstream_has("stable", "1.1", &[("VERSION", "1.1\n")]);
    let plan = planned(&f, &[]);
    assert_eq!(plan[0]["release"], "1.1-arf-8");
    assert_eq!(f.candidate("1.1")["release"], plan[0]["release"]);
}

#[test]
fn status_and_plan_take_the_floor_from_the_line_of_the_tag() {
    let f = Fixture::adopted();
    f.upstream_has("main", "2.alpha", &[("src/b.txt", "alpha\n")]);
    f.release("2.alpha");
    f.git(&["checkout", "-q", "-B", "next", "origin/next"]);
    let config = format!("{}[release.first_build]\n\"2.beta\" = 5\n", f.config());
    commit(
        &f.fork,
        &[("arf/fork.toml", &config)],
        "A floor on next alone",
    );
    f.git(&["push", "-q", "origin", "next"]);
    f.upstream_has("main", "2.beta", &[("src/b.txt", "beta\n")]);
    let status: Value = serde_json::from_str(&f.ok(&["status", "--json"]).out).unwrap();
    let beta = status["tags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["tag"] == "2.beta")
        .unwrap();
    assert_eq!(beta["next_build"], 5);
    assert_eq!(planned(&f, &[])[0]["release"], "2.beta-arf-5");
    assert_eq!(f.candidate("2.beta")["release"], "2.beta-arf-5");
}
