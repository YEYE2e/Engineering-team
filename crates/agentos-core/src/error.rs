use thiserror::Error;

/// Domain and application errors for AgentOS with deterministic exit codes.
#[derive(Debug, Error)]
pub enum AgentOsError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("security policy violation: {0}")]
    SecurityViolation(String),

    #[error("path safety error: {0}")]
    PathSafety(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error("sync conflict: {0}")]
    SyncConflict(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("unauthorized or missing credentials: {0}")]
    Unauthorized(String),

    #[error("unsupported operation: {0}")]
    Unsupported(String),

    #[error("state database error: {0}")]
    State(#[from] rusqlite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("runtime error: {0}")]
    Runtime(String),
}

impl AgentOsError {
    /// Deterministic CLI exit code mapping.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Config(_) | Self::Validation(_) => 2,
            Self::SecurityViolation(_) | Self::PathSafety(_) => 2,
            Self::Unauthorized(_) => 4,
            Self::SyncConflict(_) => 5,
            Self::NotFound(_)
            | Self::Unsupported(_)
            | Self::State(_)
            | Self::Io(_)
            | Self::Runtime(_) => 1,
        }
    }
}

pub type Result<T> = std::result::Result<T, AgentOsError>;
