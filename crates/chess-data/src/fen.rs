//! FEN parsing, validation, and export.
//!
//! `chess-data` accepts full six-field FEN strings. Semantic validation
//! (legal piece placement, kings, castling rights, en passant square) is
//! delegated to `chess-core`.

use chess_core::{CoreError, Position};

use crate::error::{DataError, Result};

/// Parses and validates a six-field FEN string.
pub fn parse_fen(fen: &str) -> Result<Position> {
    let trimmed = fen.trim();
    if trimmed.is_empty() {
        return Err(DataError::InvalidFen("FEN string is empty".to_owned()));
    }

    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    if fields.len() != 6 {
        return Err(DataError::InvalidFen(format!(
            "expected 6 space-separated fields (piece placement, side to move, castling rights, \
             en passant square, halfmove clock, fullmove number), found {}",
            fields.len()
        )));
    }

    parse_u32_field("halfmove clock", fields[4])?;
    let fullmove = parse_u32_field("fullmove number", fields[5])?;
    if fullmove == 0 {
        return Err(DataError::InvalidFen(
            "fullmove number must be at least 1".to_owned(),
        ));
    }

    let normalized = fields.join(" ");
    Position::from_fen(&normalized).map_err(map_core_fen_error)
}

/// Checks that `fen` is a valid six-field FEN string.
pub fn validate_fen(fen: &str) -> Result<()> {
    parse_fen(fen).map(|_| ())
}

/// Exports a position as FEN.
pub fn export_fen(position: &Position) -> String {
    position.to_fen()
}

/// Parses a FEN string and returns its canonical six-field representation.
pub fn normalize_fen(fen: &str) -> Result<String> {
    Ok(export_fen(&parse_fen(fen)?))
}

fn parse_u32_field(name: &str, value: &str) -> Result<u32> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DataError::InvalidFen(format!(
            "{name} '{value}' must be a non-negative integer"
        )));
    }

    value.parse::<u32>().map_err(|_| {
        DataError::InvalidFen(format!(
            "{name} '{value}' is out of range for a 32-bit integer"
        ))
    })
}

fn map_core_fen_error(error: CoreError) -> DataError {
    match error {
        CoreError::InvalidFen(detail) => DataError::InvalidFen(detail),
        CoreError::IllegalPosition(detail) => {
            DataError::InvalidFen(format!("illegal position: {detail}"))
        }
        other => DataError::Core(other),
    }
}
