pub mod error;
pub mod game;
pub mod position;
pub mod rules;

#[cfg(test)]
mod tests;

pub use error::{CoreError, Result};
pub use game::{Game, HistoryEntry};
pub use position::Position;
pub use rules::GameStatus;
pub use shakmaty::{Board, CastlingSide, Color, Move, Piece, Role, Square};
