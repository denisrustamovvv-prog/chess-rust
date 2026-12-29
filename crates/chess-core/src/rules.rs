use crate::position::Position;

/// Automatic draw after 100 half-moves (50 moves by each side) without a pawn
/// move or capture.
pub const FIFTY_MOVE_RULE_HALFMOVES: u32 = 100;

/// Current state of a game.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum GameStatus {
    InProgress,
    Check,
    Checkmate,
    Stalemate,
    Draw,
}

impl GameStatus {
    /// Whether the game has ended (checkmate, stalemate or draw).
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Checkmate | Self::Stalemate | Self::Draw)
    }

    /// Whether play can continue (`InProgress` or `Check`).
    pub const fn is_in_progress(self) -> bool {
        matches!(self, Self::InProgress | Self::Check)
    }
}

/// Evaluates the game status for a position.
///
/// Priority: checkmate, stalemate, automatic draw (insufficient material,
/// 50-move rule, threefold repetition), check, game in progress.
pub(crate) fn evaluate_status(position: &Position, threefold_repetition: bool) -> GameStatus {
    if position.is_checkmate() {
        GameStatus::Checkmate
    } else if position.is_stalemate() {
        GameStatus::Stalemate
    } else if position.is_insufficient_material()
        || position.halfmoves() >= FIFTY_MOVE_RULE_HALFMOVES
        || threefold_repetition
    {
        GameStatus::Draw
    } else if position.is_check() {
        GameStatus::Check
    } else {
        GameStatus::InProgress
    }
}
