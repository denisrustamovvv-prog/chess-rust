use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("core error: {0}")]
    Core(#[from] chess_core::CoreError),

    #[error("invalid engine configuration: {0}")]
    InvalidConfig(String),

    #[error("failed to start engine '{path}': {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("engine I/O error ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid UCI syntax: {0}")]
    InvalidUci(String),

    #[error("UCI protocol error: {0}")]
    Protocol(String),

    #[error("engine timeout: {0}")]
    Timeout(String),

    #[error("engine process is not available: {0}")]
    Exited(String),

    #[error("invalid engine state: {0}")]
    InvalidState(String),

    #[error("engine error: {0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;
