//! The state records of `docs/watcher.md` 6.2, as far as the dry run needs them. A dry run
//! keeps them in a database of its own, in memory or in a folder it was given; never in the
//! service's state folder.

use crate::error::{Error, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};

const SCHEMA: i64 = 1;
const FILE: &str = "dry-run.db";
/// The state of a job whose brief has been written out; before that it is `queued`.
const BRIEFED: &str = "briefed";

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS repo (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, registered TEXT,
  doctor_result TEXT, doctor_time TEXT, needs_doctor INTEGER NOT NULL DEFAULT 1);
CREATE TABLE IF NOT EXISTS run (
  run_id INTEGER PRIMARY KEY, repository INTEGER NOT NULL, workflow TEXT NOT NULL,
  head_commit TEXT NOT NULL, branch TEXT, tag TEXT, conclusion TEXT, class TEXT, skipped TEXT);
CREATE TABLE IF NOT EXISTS job (
  id INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE, class TEXT NOT NULL,
  repository INTEGER NOT NULL, line TEXT, tag TEXT, state TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0, reason TEXT, created TEXT NOT NULL, updated TEXT NOT NULL,
  release_name TEXT, date_used INTEGER, series_head TEXT, candidate TEXT, pull_request INTEGER,
  checks TEXT, vm_result TEXT, coverage TEXT);
CREATE TABLE IF NOT EXISTS event (
  id INTEGER PRIMARY KEY, job INTEGER REFERENCES job(id), time TEXT NOT NULL,
  step TEXT NOT NULL, outcome TEXT NOT NULL, detail TEXT);
";

pub struct Store {
    db: Connection,
}

/// What a run was, as recorded.
pub struct RunRecord<'a> {
    pub repository: u64,
    pub workflow: &'a str,
    pub run: u64,
    pub head: &'a str,
    pub branch: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub conclusion: Option<&'a str>,
    pub class: Option<&'a str>,
    pub skipped: Option<&'a str>,
}

pub struct JobRecord<'a> {
    pub key: &'a str,
    pub class: &'a str,
    pub repository: u64,
    pub tag: Option<&'a str>,
    pub reason: &'a str,
}

/// Whether [`Store::add_job`] made a job or the key had one.
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    New(i64),
    /// The key has a job whose brief was never written out: it is still to be done.
    Pending(i64),
    Existing(i64),
}

/// What [`Store::see_repo`] knows of a repository from before.
#[derive(Debug, PartialEq, Eq)]
pub struct Seen {
    pub renamed_from: Option<String>,
    /// The name under which it was first found registered.
    pub registered: Option<String>,
}

fn state_error(e: rusqlite::Error) -> Error {
    Error::Other(format!("state: {e}"))
}

/// `path` with its links resolved as far as it exists, and the rest without `.` and `..`.
fn real(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
        if let Ok(resolved) = out.canonicalize() {
            out = resolved;
        }
    }
    Ok(out)
}

impl Store {
    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory().map_err(state_error)?)
    }

    /// A dry run's database in `dir`, which must lie outside `configured`, the service's state
    /// folder, and not hold it.
    pub fn in_folder(dir: &Path, configured: &Path) -> Result<Self> {
        let (ours, theirs) = (real(dir)?, real(configured)?);
        if ours.starts_with(&theirs) || theirs.starts_with(&ours) {
            return Err(Error::Usage(format!(
                "--dry-run-state must not be, hold or lie in service.state_dir ({})",
                configured.display()
            )));
        }
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&ours)
            .map_err(|e| Error::Other(format!("cannot make {}: {e}", ours.display())))?;
        let file = ours.join(FILE);
        if std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink()) {
            return Err(Error::Usage(format!("{} is a link", file.display())));
        }
        Self::prepare(Connection::open(file).map_err(state_error)?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(10))
            .map_err(state_error)?;
        // What is there is read before anything is written: another program's database, or
        // one of another schema, stays as it is.
        let change = rusqlite::Transaction::new_unchecked(&db, TransactionBehavior::Immediate)
            .map_err(state_error)?;
        let empty: bool = change
            .query_row("SELECT COUNT(*) = 0 FROM sqlite_master", [], |r| r.get(0))
            .map_err(state_error)?;
        if empty {
            change.execute_batch(TABLES).map_err(state_error)?;
            change
                .execute(
                    "INSERT INTO meta VALUES ('schema', ?1)",
                    [SCHEMA.to_string()],
                )
                .map_err(state_error)?;
        } else {
            let found: Option<String> = change
                .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(|e| Error::Other(format!("state: no schema to read: {e}")))?;
            if found != Some(SCHEMA.to_string()) {
                return Err(Error::Other(format!(
                    "state: schema {found:?}, this program writes {SCHEMA}"
                )));
            }
        }
        change.commit().map_err(state_error)?;
        Ok(Store { db })
    }

    fn meta(&self, key: &str) -> Result<Option<String>> {
        self.db
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(state_error)
    }

    /// When this database was first used; `now` when this is the first time.
    pub fn first_start(&self, now: &str) -> Result<String> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO meta VALUES ('first_start', ?1)",
                [now],
            )
            .map_err(state_error)?;
        Ok(self.meta("first_start")?.unwrap_or_else(|| now.into()))
    }

    /// Record a repository by its id. `registered` is the name of the `[[repo]]` entry that
    /// names it now, when one does.
    pub fn see_repo(&self, id: u64, name: &str, registered: Option<&str>) -> Result<Seen> {
        let before: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT name, registered FROM repo WHERE id = ?1",
                [id as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(state_error)?;
        self.db
            .execute(
                "INSERT INTO repo (id, name, registered) VALUES (?1, ?2, ?3)
                 ON CONFLICT (id) DO UPDATE SET name = ?2,
                 registered = COALESCE(?3, repo.registered)",
                params![id as i64, name, registered],
            )
            .map_err(state_error)?;
        // A name registers one repository: whoever had the entry before has it no longer.
        if let Some(registered) = registered {
            self.db
                .execute(
                    "UPDATE repo SET registered = NULL
                     WHERE id <> ?1 AND lower(registered) = lower(?2)",
                    params![id as i64, registered],
                )
                .map_err(state_error)?;
        }
        Ok(match before {
            Some((old, kept)) => Seen {
                renamed_from: (old != name).then_some(old),
                registered: registered.map(String::from).or(kept),
            },
            None => Seen {
                renamed_from: None,
                registered: registered.map(String::from),
            },
        })
    }

    pub fn record_run(&self, run: &RunRecord) -> Result<()> {
        self.write_run("REPLACE", run)
    }

    /// Record a run that is not recorded yet; a row that is there stays as it is.
    pub fn record_new_run(&self, run: &RunRecord) -> Result<()> {
        self.write_run("IGNORE", run)
    }

    fn write_run(&self, clash: &str, run: &RunRecord) -> Result<()> {
        self.db
            .execute(
                &format!("INSERT OR {clash} INTO run VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
                params![
                    run.run as i64,
                    run.repository as i64,
                    run.workflow,
                    run.head,
                    run.branch,
                    run.tag,
                    run.conclusion,
                    run.class,
                    run.skipped
                ],
            )
            .map_err(state_error)?;
        Ok(())
    }

    /// Make the job of a key, once. The job and its first event are stored together.
    pub fn add_job(&mut self, job: &JobRecord, now: &str) -> Result<Added> {
        let change = self.db.transaction().map_err(state_error)?;
        let made = change
            .execute(
                "INSERT INTO job (key, class, repository, tag, state, reason, created, updated)
                 VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?6, ?6) ON CONFLICT (key) DO NOTHING",
                params![
                    job.key,
                    job.class,
                    job.repository as i64,
                    job.tag,
                    job.reason,
                    now
                ],
            )
            .map_err(state_error)?;
        let (id, state): (i64, String) = change
            .query_row("SELECT id, state FROM job WHERE key = ?1", [job.key], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(state_error)?;
        if made == 1 {
            change
                .execute(
                    "INSERT INTO event (job, time, step, outcome, detail)
                     VALUES (?1, ?2, 'queued', 'ok', ?3)",
                    params![id, now, job.reason],
                )
                .map_err(state_error)?;
        }
        change.commit().map_err(state_error)?;
        Ok(match made {
            1 => Added::New(id),
            _ if state == BRIEFED => Added::Existing(id),
            _ => Added::Pending(id),
        })
    }

    /// The brief of each of these jobs has been written out.
    pub fn briefed(&mut self, jobs: &[i64], now: &str) -> Result<()> {
        let change = self.db.transaction().map_err(state_error)?;
        for job in jobs {
            change
                .execute(
                    "UPDATE job SET state = ?2, updated = ?3 WHERE id = ?1",
                    params![job, BRIEFED, now],
                )
                .map_err(state_error)?;
            change
                .execute(
                    "INSERT INTO event (job, time, step, outcome) VALUES (?1, ?2, ?3, 'ok')",
                    params![job, now, BRIEFED],
                )
                .map_err(state_error)?;
        }
        change.commit().map_err(state_error)
    }

    /// The number of rows of a table, for tests.
    pub fn count(&self, table: &str) -> Result<u64> {
        let table = ["meta", "repo", "run", "job", "event"]
            .into_iter()
            .find(|t| *t == table)
            .ok_or_else(|| Error::Other(format!("state: no table {table}")))?;
        self.db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n as u64)
            .map_err(state_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(key: &str) -> JobRecord<'_> {
        JobRecord {
            key,
            class: "own-ci",
            repository: 1,
            tag: None,
            reason: "run 1",
        }
    }

    #[test]
    fn a_key_makes_one_job() {
        let mut store = Store::in_memory().unwrap();
        let now = "2026-12-28T00:00:00Z";
        assert_eq!(store.add_job(&job("k"), now).unwrap(), Added::New(1));
        assert_eq!(store.add_job(&job("k"), now).unwrap(), Added::Pending(1));
        store.briefed(&[1], now).unwrap();
        assert_eq!(store.add_job(&job("k"), now).unwrap(), Added::Existing(1));
        assert_eq!(store.add_job(&job("l"), now).unwrap(), Added::New(2));
        assert_eq!(store.count("job").unwrap(), 2);
        assert_eq!(store.count("event").unwrap(), 3);
    }

    #[test]
    fn the_first_start_stays() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.first_start("a").unwrap(), "a");
        assert_eq!(store.first_start("b").unwrap(), "a");
    }

    #[test]
    fn a_renamed_repository_keeps_its_record() {
        let store = Store::in_memory().unwrap();
        store.see_repo(9, "o/old", Some("o/old")).unwrap();
        let seen = store.see_repo(9, "o/new", None).unwrap();
        assert_eq!(seen.renamed_from.as_deref(), Some("o/old"));
        assert_eq!(seen.registered.as_deref(), Some("o/old"));
        assert_eq!(store.count("repo").unwrap(), 1);
    }

    #[test]
    fn the_service_state_folder_is_not_to_be_used() {
        let dir = std::env::temp_dir().join(format!("watch-state-{}", std::process::id()));
        let configured = dir.join("service");
        for wrong in [
            configured.clone(),
            configured.join("inner"),
            dir.join("x/../service"),
            dir.clone(),
        ] {
            assert!(
                Store::in_folder(&wrong, &configured).is_err(),
                "{}",
                wrong.display()
            );
        }
        assert!(!configured.exists());
        assert!(Store::in_folder(&dir.join("dry"), &configured).is_ok());
        assert!(!configured.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_database_that_is_not_this_programs_is_refused_untouched() {
        let dir = std::env::temp_dir().join(format!("watch-foreign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (case, sql) in [
            ("another program's", "CREATE TABLE notes (text TEXT)"),
            (
                "another schema",
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO meta VALUES ('schema', '2')",
            ),
            (
                "no schema row",
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
            ),
        ] {
            let ours = dir.join(case);
            std::fs::create_dir_all(&ours).unwrap();
            let file = ours.join(FILE);
            Connection::open(&file).unwrap().execute_batch(sql).unwrap();
            let before = std::fs::read(&file).unwrap();
            let error = Store::in_folder(&ours, &dir.join("service"))
                .err()
                .expect(case);
            assert!(error.to_string().contains("schema"), "{case}: {error}");
            assert_eq!(std::fs::read(&file).unwrap(), before, "{case}");
        }
        // A database of its own is opened again.
        let ours = dir.join("ours");
        Store::in_folder(&ours, &dir.join("service")).unwrap();
        Store::in_folder(&ours, &dir.join("service")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn links_and_other_ways_to_the_service_folder_are_seen_through() {
        let dir = std::env::temp_dir().join(format!("watch-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let configured = dir.join("service");
        std::fs::create_dir_all(&configured).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&configured, &link).unwrap();
        // A relative folder is taken from where the test runs: the same one, another way.
        let here = std::env::current_dir().unwrap();
        let up: std::path::PathBuf = here.components().skip(1).map(|_| "..").collect();
        let relative = up.join(configured.strip_prefix("/").unwrap());
        assert!(relative.is_relative());
        for wrong in [&link, &link.join("inner"), &relative] {
            assert!(
                matches!(Store::in_folder(wrong, &configured), Err(Error::Usage(_))),
                "{}",
                wrong.display()
            );
        }
        assert_eq!(std::fs::read_dir(&configured).unwrap().count(), 0);

        let ours = dir.join("dry");
        std::fs::create_dir_all(&ours).unwrap();
        let other = configured.join("watch.db");
        std::fs::write(&other, "").unwrap();
        std::os::unix::fs::symlink(&other, ours.join(FILE)).unwrap();
        assert!(matches!(
            Store::in_folder(&ours, &configured),
            Err(Error::Usage(_))
        ));
        assert_eq!(std::fs::metadata(&other).unwrap().len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_is_no_database_and_a_locked_one_are_errors() {
        let dir = std::env::temp_dir().join(format!("watch-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ours = dir.join("dry");
        std::fs::create_dir_all(&ours).unwrap();
        let text = "not a database\n".repeat(20);
        std::fs::write(ours.join(FILE), &text).unwrap();
        assert!(Store::in_folder(&ours, &dir.join("service")).is_err());
        assert_eq!(std::fs::read_to_string(ours.join(FILE)).unwrap(), text);

        std::fs::remove_file(ours.join(FILE)).unwrap();
        Store::in_folder(&ours, &dir.join("service")).unwrap();
        let holder = Connection::open(ours.join(FILE)).unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
        // Waited for, then given up.
        let error = Store::in_folder(&ours, &dir.join("service"))
            .err()
            .expect("locked");
        assert!(error.to_string().contains("locked"), "{error}");
        drop(holder);
        Store::in_folder(&ours, &dir.join("service")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
