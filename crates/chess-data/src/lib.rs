pub mod error;
pub mod fen;
pub mod pgn;
pub mod settings;
pub mod storage;

#[cfg(test)]
mod tests;

pub use error::{DataError, Result};
pub use fen::{export_fen, normalize_fen, parse_fen, validate_fen};
pub use pgn::{GameResult, PgnGame, export_pgn, parse_pgn};
pub use settings::{AppSettings, SETTINGS_VERSION};
pub use storage::{
    load_or_default_settings, load_settings, read_to_string, safe_join, save_settings,
    validate_file_path, write_atomic,
};
