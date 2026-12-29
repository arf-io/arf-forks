//! Every way a command can end without doing its work, and its exit code.

use serde::Serialize;
use std::fmt;

/// The patch at which a replay stopped.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Conflict {
    /// Position in the series, counted from 1.
    pub position: usize,
    pub total: usize,
    pub commit: String,
    pub subject: String,
    pub files: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    /// Wrong arguments.
    Usage(String),
    /// Wrong or missing configuration.
    Config(String),
    Conflict(Conflict),
    /// The two sides of a promotion do not merge.
    MergeConflict(String),
    /// The merge of a promotion is not the tree that was checked.
    Unchecked(String),
    /// Paths of the upstream tag that the fork claims as its own.
    Collision(Vec<String>),
    /// The series is not a linear run of non-merge commits on the tag.
    NotLinear(String),
    /// A series commit changes a file that belongs to the first-parent chain.
    OwnedInSeries {
        commit: String,
        paths: Vec<String>,
    },
    /// A tag of main's series that does not descend from what main ships.
    NotContinuation(String),
    /// Upstream moved tags that are here already.
    TagMoved(String),
    /// The settings name another upstream address than the caller's.
    UrlDiffers(String),
    /// A series commit whose committer is not the fork's identity.
    ForeignCommitter {
        commit: String,
        committer: String,
    },
    /// Violated invariants, one line each.
    Verify(Vec<String>),
    /// A line with nothing to go on from: its first release has to be adopted.
    NoRelease(String),
    /// The remote moved or refused the push.
    Remote(String),
    /// Upstream did not answer in time.
    UpstreamDeadline(String),
    Nothing(String),
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The same error with its sentence passed through `clean`. For the errors that carry text
    /// from outside; the others name only commits and paths.
    pub fn map_message(self, clean: impl Fn(&str) -> String) -> Self {
        match self {
            Error::Usage(m) => Error::Usage(clean(&m)),
            Error::Config(m) => Error::Config(clean(&m)),
            Error::MergeConflict(m) => Error::MergeConflict(clean(&m)),
            Error::Unchecked(m) => Error::Unchecked(clean(&m)),
            Error::Remote(m) => Error::Remote(clean(&m)),
            Error::Nothing(m) => Error::Nothing(clean(&m)),
            Error::Other(m) => Error::Other(clean(&m)),
            other => other,
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Error::Other(_) => 1,
            Error::Usage(_) | Error::Config(_) | Error::NotContinuation(_) => 2,
            Error::ForeignCommitter { .. } | Error::TagMoved(_) | Error::UrlDiffers(_) => 2,
            Error::NoRelease(_) | Error::UpstreamDeadline(_) => 2,
            Error::Conflict(_) | Error::MergeConflict(_) => 3,
            Error::Nothing(_) => 4,
            Error::Collision(_) | Error::OwnedInSeries { .. } => 5,
            Error::NotLinear(_) | Error::Verify(_) | Error::Unchecked(_) => 6,
            Error::Remote(_) => 7,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Error::Usage(_) => "usage",
            Error::Config(_) => "configuration",
            Error::Conflict(_) => "conflict",
            Error::MergeConflict(_) => "merge-conflict",
            Error::Unchecked(_) => "unchecked-result",
            Error::Collision(_) => "owned-collision",
            Error::NotLinear(_) => "not-linear",
            Error::OwnedInSeries { .. } => "owned-in-series",
            Error::Verify(_) => "verification",
            Error::ForeignCommitter { .. } => "foreign-committer",
            Error::TagMoved(_) => "upstream-tag-moved",
            Error::UrlDiffers(_) => "upstream-url-differs",
            Error::NotContinuation(_) => "not-a-continuation",
            Error::NoRelease(_) => "no-release",
            Error::Remote(_) => "remote",
            Error::UpstreamDeadline(_) => "upstream-deadline",
            Error::Nothing(_) => "nothing-to-do",
            Error::Other(_) => "error",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(m)
            | Error::NotLinear(m)
            | Error::MergeConflict(m)
            | Error::Unchecked(m)
            | Error::NotContinuation(m)
            | Error::TagMoved(m)
            | Error::UrlDiffers(m)
            | Error::NoRelease(m)
            | Error::Remote(m)
            | Error::UpstreamDeadline(m)
            | Error::Nothing(m)
            | Error::Other(m) => f.write_str(m),
            Error::Config(m) => write!(f, "configuration: {m}"),
            Error::Conflict(c) => {
                write!(
                    f,
                    "conflict at patch {} of {} ({} {}) in: {}",
                    c.position,
                    c.total,
                    c.commit,
                    c.subject,
                    c.files.join(", ")
                )
            }
            Error::Collision(paths) => {
                write!(f, "owned path collides with upstream: {}", paths.join(", "))
            }
            Error::OwnedInSeries { commit, paths } => write!(
                f,
                "series commit {commit} changes files the fork owns: {}",
                paths.join(", ")
            ),
            Error::ForeignCommitter { commit, committer } => write!(
                f,
                "foreign-committer: series commit {commit} has the committer {committer}, \
                 not the fork's identity; --recommit re-creates the series with it"
            ),
            Error::Verify(violations) => {
                write!(f, "verification failed:\n  {}", violations.join("\n  "))
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Other(e.to_string())
    }
}
