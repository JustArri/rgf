use std::path::PathBuf;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

/// Exit codes of the original omgf script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitKind {
    Generic,
    Usage,
    NotConform,
    Dirty,
    Conflict,
}

impl ExitKind {
    pub const fn code(self) -> u8 {
        match self {
            ExitKind::Generic => 1,
            ExitKind::Usage => 2,
            ExitKind::NotConform => 3,
            ExitKind::Dirty => 4,
            ExitKind::Conflict => 5,
        }
    }

    pub const fn summary(self) -> Option<&'static str> {
        match self {
            ExitKind::Generic => Some("Generic error occurred (see REPORTING BUGS)."),
            ExitKind::Usage => None,
            ExitKind::NotConform => {
                Some("Git is not conform with OMGF model (see conform option).")
            }
            ExitKind::Dirty => Some("Git status is not empty (see force option)."),
            ExitKind::Conflict => Some("Git conflict occurred (see 'git status')."),
        }
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    NotConform(String),

    #[error("Uncommitted changes")]
    Uncommitted,

    /// Holds the output of the failed merge.
    #[error("{0}")]
    Conflict(String),

    #[error("{0}")]
    Failed(String),

    /// Git already printed its diagnostics to stderr.
    #[error("command 'git {args}' failed")]
    GitFailed { args: String },

    #[error("operation declined")]
    Declined,

    #[error("{0}")]
    Usage(String),

    #[error("failed to execute git: {0}")]
    GitSpawn(#[source] std::io::Error),

    #[error("failed to execute '{cmd}': {source}")]
    CommandSpawn {
        cmd: String,

        #[source]
        source: std::io::Error,
    },

    #[error("command '{0}' failed")]
    CommandFailed(String),

    #[error("file '{path}': {source}")]
    Io {
        path: PathBuf,

        #[source]
        source: std::io::Error,
    },

    #[error("terminal I/O error: {0}")]
    Terminal(#[source] std::io::Error),
}

impl Error {
    pub fn failed(msg: impl Into<String>) -> Self {
        Error::Failed(msg.into())
    }

    pub fn not_conform(msg: impl Into<String>) -> Self {
        Error::NotConform(msg.into())
    }

    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io { path: path.into(), source }
    }

    pub fn kind(&self) -> ExitKind {
        match self {
            Error::NotConform(_) => ExitKind::NotConform,
            Error::Uncommitted => ExitKind::Dirty,
            Error::Conflict(_) => ExitKind::Conflict,
            Error::Usage(_) => ExitKind::Usage,
            _ => ExitKind::Generic,
        }
    }

    pub fn exit_code(&self) -> u8 {
        self.kind().code()
    }

    /// omgf prints no specific message when a git command fails (git already
    /// reported it) or when the user declines a question.
    pub fn is_silent_in_compat(&self) -> bool {
        matches!(self, Error::GitFailed { .. } | Error::Declined)
    }
}
