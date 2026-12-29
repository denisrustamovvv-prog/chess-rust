use shakmaty::{
    Board, CastlingMode, Chess, Color, EnPassantMode, Move, Piece, Position as _, Role, Square,
    fen::Fen, uci::UciMove,
};

use crate::error::{CoreError, Result};

/// A standard chess position.
///
/// Wraps [`shakmaty::Chess`] and exposes the application-facing API for
/// FEN loading, legal move generation, and UCI move conversion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    chess: Chess,
}

impl Position {
    /// Creates the standard initial position.
    pub fn new() -> Self {
        Self {
            chess: Chess::new(),
        }
    }

    /// Loads a position from FEN using standard castling rules.
    pub fn from_fen(fen: &str) -> Result<Self> {
        let trimmed = fen.trim();
        let parsed: Fen = trimmed
            .parse()
            .map_err(|err| CoreError::InvalidFen(format!("{trimmed}: {err}")))?;
        let chess = parsed
            .into_position::<Chess>(CastlingMode::Standard)
            .map_err(|err| CoreError::IllegalPosition(format!("{trimmed}: {err}")))?;

        Ok(Self { chess })
    }

    /// Serializes the position to FEN.
    pub fn to_fen(&self) -> String {
        Fen::from_position(&self.chess, EnPassantMode::Always).to_string()
    }

    /// Returns the underlying `shakmaty` position.
    pub fn as_chess(&self) -> &Chess {
        &self.chess
    }

    /// Side to move.
    pub fn turn(&self) -> Color {
        self.chess.turn()
    }

    /// Piece placement.
    pub fn board(&self) -> &Board {
        self.chess.board()
    }

    /// Returns the piece on a square, if any.
    pub fn piece_at(&self, square: Square) -> Option<Piece> {
        self.chess.board().piece_at(square)
    }

    /// Generates all legal moves.
    pub fn legal_moves(&self) -> Vec<Move> {
        self.chess.legal_moves().iter().copied().collect()
    }

    /// Generates legal moves whose origin square is `from`.
    ///
    /// For castling moves this is the king square.
    pub fn legal_moves_from(&self, from: Square) -> Vec<Move> {
        self.legal_moves()
            .into_iter()
            .filter(|m| m.from() == Some(from))
            .collect()
    }

    /// Checks whether a move is legal in this position.
    pub fn is_legal(&self, chess_move: Move) -> bool {
        self.chess.is_legal(chess_move)
    }

    /// Finds a legal move by its UCI-style origin, destination, and promotion.
    ///
    /// For castling, `to` is the king's destination (`g1`/`c1`/`g8`/`c8`).
    /// For promotion, `promotion` must be specified.
    pub fn find_move(&self, from: Square, to: Square, promotion: Option<Role>) -> Option<Move> {
        self.legal_moves()
            .into_iter()
            .find(|&m| match UciMove::from_standard(m) {
                UciMove::Normal {
                    from: f,
                    to: t,
                    promotion: p,
                } => f == from && t == to && p == promotion,
                _ => false,
            })
    }

    /// Applies a legal move and returns the resulting position.
    pub fn play(&self, chess_move: Move) -> Result<Self> {
        if !self.is_legal(chess_move) {
            return Err(CoreError::IllegalMove(Self::move_to_uci(chess_move)));
        }

        let mut next = self.clone();
        next.chess.play_unchecked(chess_move);
        Ok(next)
    }

    /// Converts a move to standard UCI notation (castling as king move).
    pub fn move_to_uci(chess_move: Move) -> String {
        UciMove::from_standard(chess_move).to_string()
    }

    /// Parses UCI text and validates it as a legal move in this position.
    pub fn parse_uci(&self, uci: &str) -> Result<Move> {
        let trimmed = uci.trim();
        let parsed: UciMove = trimmed
            .parse()
            .map_err(|_| CoreError::InvalidUciMove(trimmed.to_owned()))?;

        parsed
            .to_move(&self.chess)
            .map_err(|_| CoreError::IllegalMove(trimmed.to_owned()))
    }

    /// Returns all legal moves in UCI notation.
    pub fn legal_moves_uci(&self) -> Vec<String> {
        self.legal_moves()
            .into_iter()
            .map(Self::move_to_uci)
            .collect()
    }

    /// Whether the side to move is in check.
    pub fn is_check(&self) -> bool {
        self.chess.is_check()
    }

    /// Whether the side to move is checkmated.
    pub fn is_checkmate(&self) -> bool {
        self.chess.is_checkmate()
    }

    /// Whether the side to move is stalemated.
    pub fn is_stalemate(&self) -> bool {
        self.chess.is_stalemate()
    }

    /// Whether neither side has sufficient material to force mate.
    pub fn is_insufficient_material(&self) -> bool {
        self.chess.is_insufficient_material()
    }

    /// Half-move clock since the last pawn move or capture.
    pub fn halfmoves(&self) -> u32 {
        self.chess.halfmoves()
    }

    /// Full-move number.
    pub fn fullmoves(&self) -> u32 {
        self.chess.fullmoves().get()
    }
}

impl Default for Position {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for Position {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_fen())
    }
}
