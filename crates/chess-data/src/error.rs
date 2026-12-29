use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DataError {
    #[error("core error: {0}")]
    Core(#[from] chess_core::CoreError),

    #[error("invalid FEN: {0}")]
    InvalidFen(String),

    #[error("invalid PGN: {0}")]
    InvalidPgn(String),

    #[error("invalid settings: {0}")]
    InvalidSettings(String),

    #[error("unsafe path: {0}")]
    UnsafePath(String),

    #[error("I/O error at '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("data error: {0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, DataError>;
