use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid FEN: {0}")]
    InvalidFen(String),
    #[error("illegal position: {0}")]
    IllegalPosition(String),
    #[error("invalid UCI move: {0}")]
    InvalidUciMove(String),
    #[error("illegal move: {0}")]
    IllegalMove(String),
    #[error("invalid state: {0}")]
    InvalidState(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
