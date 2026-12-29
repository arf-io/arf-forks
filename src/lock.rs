//! One run at a time writes to a repository, and what a killed run left there is removed.

use crate::error::{Error, Result};
use crate::git::{seconds, Git};
use std::fs::{File, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const WAIT: &str = "ARF_FORKS_LOCK_WAIT";
const WAIT_DEFAULT: u64 = 60;

/// Held until it is dropped, or until the process ends however it ends.
pub struct Lock(#[allow(dead_code)] File);

/// Wait for this repository's turn. All its work trees share it.
pub fn hold(git: &Git) -> Result<Lock> {
    let path = git.common_dir()?.join("arf-forks.lock");
    let wait = seconds(WAIT, WAIT_DEFAULT)?;
    let cannot = |e: std::io::Error| Error::Other(format!("cannot lock {}: {e}", path.display()));
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(cannot)?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if start.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::WouldBlock) => {
                let mut holder = String::new();
                file.read_to_string(&mut holder).map_err(cannot)?;
                return Err(Error::Other(format!(
                    "another arf-forks (pid {}) is at work in this repository; waited {} s ({WAIT})",
                    holder.trim(),
                    wait.as_secs()
                )));
            }
            Err(TryLockError::Error(e)) => return Err(cannot(e)),
        }
    }
    // The holder's name, for the one that has to wait.
    file.set_len(0).map_err(cannot)?;
    file.rewind().map_err(cannot)?;
    write!(file, "{}", std::process::id()).map_err(cannot)?;
    Ok(Lock(file))
}

/// Remove the temporary index files and replay folders of processes that are gone. To be called
/// before this process has made any: one under its own number is an older process's.
pub fn clear_stale(git: &Git) -> Result<()> {
    let common = git.common_dir()?;
    let entries = std::fs::read_dir(&common)
        .map_err(|e| Error::Other(format!("cannot read {}: {e}", common.display())))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(rest) = name
            .strip_prefix("arf-index.")
            .or_else(|| name.strip_prefix("arf-replay."))
        else {
            continue;
        };
        let Some(pid) = rest.split('.').next().and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        if pid != std::process::id() && Path::new(&format!("/proc/{pid}")).exists() {
            continue;
        }
        // Another run may be removing the same one; what matters is that it goes.
        let _ = match entry.file_type() {
            Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(entry.path()),
            _ => std::fs::remove_file(entry.path()),
        };
    }
    Ok(())
}
