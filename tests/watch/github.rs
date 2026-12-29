//! Reading GitHub's answers.

use crate::recorded::Recorded;
use arf_forks::watch::github;

#[test]
fn an_organization_is_listed_through_its_own_list() {
    let recorded = Recorded::new();
    let (repos, more) = github::repositories(&recorded, "example-org").unwrap();
    assert_eq!(repos.len(), 4);
    assert!(!more);
    assert!(recorded.asked.borrow()[1].starts_with("orgs/example-org/repos?type=all"));
}

#[test]
fn runs_are_asked_from_a_time_and_read() {
    let recorded = Recorded::new();
    let listed = github::runs(&recorded, "example-org/widget", "2026-12-01T00:00:00Z").unwrap();
    assert_eq!(listed.runs.len(), 5);
    assert!(!listed.cut && listed.unread.is_empty());
    assert!(recorded.asked.borrow()[0].contains("created=%3E%3D2026-12-01T00%3A00%3A00Z"));
}

#[test]
fn a_repository_without_runs_or_a_missing_file_is_no_error() {
    let recorded = Recorded::new();
    let since = "2026-12-01T00:00:00Z";
    let listed = github::runs(&recorded, "example-org/unknown", since).unwrap();
    assert!(listed.runs.is_empty());
    let file = github::file(&recorded, "example-org/widget", "no/such", "main").unwrap();
    assert!(file.is_none());
    let log = github::log_tail(&recorded, "example-org/widget", 1, 100).unwrap();
    assert!(log.is_none());
}

#[test]
fn a_missing_field_is_an_error_that_names_it() {
    let recorded = Recorded::new().route(
        "repos/example-org/notes-app/actions/runs?status=completed&per_page=100&page=1",
        Some("runs-missing-field.json"),
    );
    let listed = github::runs(&recorded, "example-org/notes-app", "2026-12-01T00:00:00Z").unwrap();
    assert!(listed.runs.is_empty() && !listed.cut);
    assert_eq!(listed.unread.len(), 1);
    assert!(
        listed.unread[0].contains("run 8001")
            && listed.unread[0].contains("missing field `head_sha`"),
        "{:?}",
        listed.unread
    );
}

const ORG_PAGE: &str = "orgs/example-org/repos?type=all&per_page=100&page=";

/// A page of repositories with made-up names.
fn repositories_page(from: usize, count: usize) -> Vec<u8> {
    let page: Vec<_> = (from..from + count)
        .map(|n| {
            serde_json::json!({
                "id": n, "name": format!("r{n}"), "full_name": format!("example-org/r{n}"),
                "fork": false, "default_branch": "main", "archived": false, "disabled": false,
            })
        })
        .collect();
    serde_json::to_vec(&page).unwrap()
}

/// The repositories of pages of these lengths, whether they were cut, and the pages asked.
fn listed(lengths: &[usize]) -> (usize, bool, usize) {
    let mut recorded = Recorded::new();
    for (index, &count) in lengths.iter().enumerate() {
        let body = repositories_page(index * 100 + 1, count);
        recorded = recorded.body(&format!("{ORG_PAGE}{}", index + 1), body);
    }
    let (repos, cut) = github::repositories(&recorded, "example-org").unwrap();
    let asked = recorded.asked.borrow();
    let pages = asked.iter().filter(|p| p.starts_with(ORG_PAGE)).count();
    (repos.len(), cut, pages)
}

#[test]
fn a_next_page_is_asked_only_after_a_full_one_and_ten_at_the_most() {
    assert_eq!(listed(&[99]), (99, false, 1));
    assert_eq!(listed(&[100, 0]), (100, false, 2));
    assert_eq!(listed(&[100, 1]), (101, false, 2));
    assert_eq!(listed(&[100; 11]), (1000, true, 10));
}

#[test]
fn more_runs_counted_than_listed_is_a_cut_list() {
    let path = "repos/example-org/widget/actions/runs?status=completed&per_page=100&page=1";
    let recorded = Recorded::new().body(path, r#"{"total_count": 3, "workflow_runs": []}"#);
    let listed = github::runs(&recorded, "example-org/widget", "2026-12-01T00:00:00Z").unwrap();
    assert!(listed.cut, "{:?}", recorded.asked.borrow());
}

#[test]
fn a_recorded_log_gets_its_token_when_it_is_read() {
    use crate::recorded::{data, stored, token, STAND_IN};
    let kept = std::fs::read_to_string(stored().join("log-91.txt")).unwrap();
    let read = std::fs::read_to_string(data().join("log-91.txt")).unwrap();
    let token = token();
    assert!(kept.contains(STAND_IN) && !kept.contains(&token));
    assert!(read.contains(&token) && !read.contains(STAND_IN));
    assert_eq!(kept.len(), read.len());
    // every other recorded file is read as it is stored
    let same = std::fs::read(stored().join("routes.json")).unwrap();
    assert_eq!(std::fs::read(data().join("routes.json")).unwrap(), same);
}
