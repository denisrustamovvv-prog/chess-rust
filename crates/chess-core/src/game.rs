use shakmaty::{Color, Move, san::SanPlus};

use crate::error::{CoreError, Result};
use crate::position::Position;
use crate::rules::{GameStatus, evaluate_status};

/// One applied move in the game history.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    chess_move: Move,
    uci: String,
    san: String,
    position_after: Position,
}

impl HistoryEntry {
    /// The move in `shakmaty` representation.
    pub fn chess_move(&self) -> Move {
        self.chess_move
    }

    /// The move in UCI notation.
    pub fn uci(&self) -> &str {
        &self.uci
    }

    /// The move in Standard Algebraic Notation (with check/mate suffix).
    pub fn san(&self) -> &str {
        &self.san
    }

    /// Position after the move was played.
    pub fn position_after(&self) -> &Position {
        &self.position_after
    }
}

/// A chess game: initial position, current position, history and redo stack.
///
/// Draw by insufficient material, the 50-move rule, and threefold repetition
/// are detected automatically. Once [`GameStatus::is_over`] is true, further
/// moves are rejected until the game is rewound with [`Game::undo`].
#[derive(Clone, Debug)]
pub struct Game {
    initial: Position,
    current: Position,
    history: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
}

impl Game {
    /// Starts a new game from the standard initial position.
    pub fn new() -> Self {
        Self::from_position(Position::new())
    }

    /// Starts a game from a FEN position.
    pub fn from_fen(fen: &str) -> Result<Self> {
        Ok(Self::from_position(Position::from_fen(fen)?))
    }

    /// Starts a game from an already constructed position.
    pub fn from_position(initial: Position) -> Self {
        Self {
            current: initial.clone(),
            initial,
            history: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    /// Current position.
    pub fn position(&self) -> &Position {
        &self.current
    }

    /// Initial position of the game.
    pub fn initial_position(&self) -> &Position {
        &self.initial
    }

    /// Side to move in the current position.
    pub fn turn(&self) -> Color {
        self.current.turn()
    }

    /// Legal moves in the current position.
    pub fn legal_moves(&self) -> Vec<Move> {
        self.current.legal_moves()
    }

    /// Evaluates the current game status.
    pub fn status(&self) -> GameStatus {
        evaluate_status(&self.current, self.is_threefold_repetition())
    }

    /// Whether the current position has occurred at least three times in the
    /// active (non-undone) game history.
    pub fn is_threefold_repetition(&self) -> bool {
        let current = &self.current;
        let mut occurrences = usize::from(&self.initial == current);
        occurrences += self
            .history
            .iter()
            .filter(|entry| &entry.position_after == current)
            .count();
        occurrences >= 3
    }

    /// Applied moves in order.
    pub fn history(&self) -> &[HistoryEntry] {
        &self.history
    }

    /// The last applied move, if any.
    pub fn last_move(&self) -> Option<&HistoryEntry> {
        self.history.last()
    }

    /// Whether there is a move to undo.
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    /// Whether there is an undone move to redo.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Applies a legal move, records it in the history, and clears redo.
    pub fn play(&mut self, chess_move: Move) -> Result<()> {
        if self.status().is_over() {
            return Err(CoreError::InvalidState("game is already over".to_owned()));
        }

        let next = self.current.play(chess_move)?;
        let uci = Position::move_to_uci(chess_move);
        let san = SanPlus::from_move(self.current.as_chess().clone(), chess_move).to_string();
        tracing::debug!(%uci, %san, "move played");

        self.history.push(HistoryEntry {
            chess_move,
            uci,
            san,
            position_after: next.clone(),
        });
        self.current = next;
        self.redo_stack.clear();

        Ok(())
    }

    /// Parses and applies a move given in UCI notation.
    ///
    /// The move is validated against the current position, so stale or illegal
    /// engine output is rejected without changing the game state.
    pub fn play_uci(&mut self, uci: &str) -> Result<Move> {
        let chess_move = self.current.parse_uci(uci)?;
        self.play(chess_move)?;
        Ok(chess_move)
    }

    /// Undoes the last move and moves it to the redo stack.
    ///
    /// Returns the undone history entry, or `None` if there is nothing to undo.
    pub fn undo(&mut self) -> Option<&HistoryEntry> {
        let entry = self.history.pop()?;
        tracing::trace!(uci = %entry.uci, "undo move");
        self.redo_stack.push(entry);

        self.current = match self.history.last() {
            Some(previous) => previous.position_after.clone(),
            None => self.initial.clone(),
        };

        self.redo_stack.last()
    }

    /// Reapplies the most recently undone move.
    ///
    /// Returns the redone history entry, or `None` if there is nothing to redo.
    pub fn redo(&mut self) -> Option<&HistoryEntry> {
        let entry = self.redo_stack.pop()?;
        tracing::trace!(uci = %entry.uci, "redo move");
        self.current = entry.position_after.clone();
        self.history.push(entry);
        self.history.last()
    }
}

impl Default for Game {
    fn default() -> Self {
        Self::new()
    }
}
