//! Pointer handling for the chess board.
//!
//! [`BoardInput`] is a small state machine that turns click and drag gestures
//! into [`BoardInputAction`]s. It knows nothing about rendering: [`crate::board`]
//! asks it what is selected / dragged and forwards pointer events to it.
//!
//! Supported gestures:
//! - click a piece of the side to move, then click a highlighted target;
//! - drag a piece of the side to move and drop it on a target square;
//! - click the selected piece again (or an empty square) to clear the selection.
//!
//! Pawn moves to the last rank open a [`PendingPromotion`] instead of producing
//! a move immediately; the promotion modal resolves it via
//! [`Position::find_move`] with an explicit promotion role.

use chess_core::{Color, Move, Position, Role, Square};
use egui::{Pos2, Response};

use crate::board::BoardGeometry;

/// Roles a pawn can promote to, in the order shown in the promotion modal.
pub const PROMOTION_ROLES: [Role; 4] = [Role::Queen, Role::Rook, Role::Bishop, Role::Knight];

/// A pawn move waiting for the player to choose a promotion piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingPromotion {
    /// Square the pawn moves from.
    pub from: Square,
    /// Square the pawn moves to (the last rank).
    pub to: Square,
    /// Colour of the promoting pawn.
    pub color: Color,
}

#[derive(Clone, Copy, Debug)]
struct DragState {
    from: Square,
    pointer: Pos2,
}

/// What the board wants the application to do after processing input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardInputAction {
    /// Nothing to do.
    None,
    /// A complete legal move was chosen.
    Move(Move),
    /// A pawn reached the last rank; the promotion modal must be shown.
    PromotionStarted(PendingPromotion),
}

/// Selection, drag and promotion state of the board.
#[derive(Clone, Debug, Default)]
pub struct BoardInput {
    selected: Option<Square>,
    drag: Option<DragState>,
    pending_promotion: Option<PendingPromotion>,
}

impl BoardInput {
    /// Currently selected square, if any.
    pub fn selected(&self) -> Option<Square> {
        self.selected
    }

    /// Origin square and current pointer position of a piece being dragged.
    pub fn dragging(&self) -> Option<(Square, Pos2)> {
        self.drag.map(|drag| (drag.from, drag.pointer))
    }

    /// Pending promotion, if the promotion modal should be visible.
    pub fn pending_promotion(&self) -> Option<PendingPromotion> {
        self.pending_promotion
    }

    /// Clears selection, drag and promotion state.
    pub fn clear(&mut self) {
        self.selected = None;
        self.drag = None;
        self.pending_promotion = None;
    }

    /// Cancels a pending promotion and clears selection / drag state.
    pub fn cancel_promotion(&mut self) {
        self.pending_promotion = None;
        self.selected = None;
        self.drag = None;
    }

    /// Clears the pending promotion after a promotion move was resolved.
    pub fn finish_promotion(&mut self) {
        self.clear();
    }

    /// Selects `square` programmatically (used for tests).
    #[cfg(test)]
    pub fn select(&mut self, square: Square) {
        self.selected = Some(square);
        self.drag = None;
    }

    /// Legal destination squares for the currently selected piece.
    ///
    /// Duplicates are removed, so a promotion target appears once and
    /// castling highlights the king's destination (`g1`/`c1`/`g8`/`c8`) rather
    /// than the rook square.
    pub fn legal_targets(&self, position: &Position) -> Vec<Square> {
        let Some(from) = self.selected else {
            return Vec::new();
        };
        if !is_selectable(position, from) {
            return Vec::new();
        }

        let mut targets = Vec::new();
        for chess_move in position.legal_moves_from(from) {
            let target = move_target(chess_move);
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        targets
    }

    /// Processes pointer interaction with the board for the current frame.
    ///
    /// `enabled` must be `false` while the game is over, while the engine is
    /// thinking, or when it is not the human player's turn.
    pub fn handle_pointer(
        &mut self,
        response: &Response,
        position: &Position,
        geometry: &BoardGeometry,
        enabled: bool,
    ) -> BoardInputAction {
        if self.pending_promotion.is_some() {
            self.drag = None;
            return BoardInputAction::None;
        }
        if !enabled {
            self.drag = None;
            return BoardInputAction::None;
        }

        if response.drag_started() {
            let origin = response
                .ctx
                .input(|input| input.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos());
            if let Some(square) = origin.and_then(|pos| geometry.square_at(pos))
                && is_selectable(position, square)
            {
                self.selected = Some(square);
                let pointer = response
                    .interact_pointer_pos()
                    .unwrap_or_else(|| geometry.center(square));
                self.drag = Some(DragState {
                    from: square,
                    pointer,
                });
            }
        }

        if response.dragged()
            && let Some(drag) = self.drag.as_mut()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            drag.pointer = pointer;
        }

        if response.drag_stopped() {
            if let Some(drag) = self.drag.take() {
                let drop_pos = response.interact_pointer_pos().unwrap_or(drag.pointer);
                match geometry.square_at(drop_pos) {
                    Some(to) if to != drag.from => {
                        return self.try_move(position, drag.from, to);
                    }
                    // Dropped back on the origin square: keep the piece selected.
                    Some(_) => self.selected = Some(drag.from),
                    // Dropped outside the board: cancel the selection.
                    None => self.selected = None,
                }
            }
            return BoardInputAction::None;
        }

        if response.clicked() {
            if let Some(square) = response
                .interact_pointer_pos()
                .and_then(|pos| geometry.square_at(pos))
            {
                return self.handle_click(position, square);
            }
            self.selected = None;
        }

        BoardInputAction::None
    }

    fn handle_click(&mut self, position: &Position, square: Square) -> BoardInputAction {
        match self.selected {
            Some(from) if from == square => {
                self.selected = None;
                BoardInputAction::None
            }
            Some(from) => {
                if is_selectable(position, square) {
                    self.selected = Some(square);
                    BoardInputAction::None
                } else {
                    self.try_move(position, from, square)
                }
            }
            None => {
                if is_selectable(position, square) {
                    self.selected = Some(square);
                }
                BoardInputAction::None
            }
        }
    }

    fn try_move(&mut self, position: &Position, from: Square, to: Square) -> BoardInputAction {
        if !is_selectable(position, from) {
            self.selected = None;
            return BoardInputAction::None;
        }

        if let Some(chess_move) = position.find_move(from, to, None) {
            self.selected = None;
            self.drag = None;
            return BoardInputAction::Move(chess_move);
        }

        let promotes = PROMOTION_ROLES
            .into_iter()
            .any(|role| position.find_move(from, to, Some(role)).is_some());
        if promotes {
            let pending = PendingPromotion {
                from,
                to,
                color: position.turn(),
            };
            self.pending_promotion = Some(pending);
            self.selected = None;
            self.drag = None;
            return BoardInputAction::PromotionStarted(pending);
        }

        self.selected = None;
        self.drag = None;
        BoardInputAction::None
    }
}

/// Destination square of a move as displayed on the board and used in UCI.
///
/// For castling `Move::to` is the rook square, so this returns the king's
/// destination (`g1`/`c1`/`g8`/`c8`) instead.
pub fn move_target(chess_move: Move) -> Square {
    match chess_move {
        Move::Castle { king, rook } => {
            let rank = king.rank().to_u32();
            let file = if rook.file().to_u32() > king.file().to_u32() {
                6
            } else {
                2
            };
            Square::new(rank * 8 + file)
        }
        _ => chess_move.to(),
    }
}

/// Origin and destination squares of `chess_move` for highlighting.
///
/// Castling is highlighted as a king move; drops have no origin and return
/// `None`.
pub fn move_endpoints(chess_move: Move) -> Option<(Square, Square)> {
    Some((chess_move.from()?, move_target(chess_move)))
}

fn is_selectable(position: &Position, square: Square) -> bool {
    position
        .piece_at(square)
        .is_some_and(|piece| piece.color == position.turn())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sq(name: &[u8; 2]) -> Square {
        Square::from_ascii(name).expect("valid square name")
    }

    #[test]
    fn move_endpoints_use_king_destination_for_castling() {
        let position = Position::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").expect("fen");
        let kingside = position.parse_uci("e1g1").expect("O-O");
        assert_eq!(move_endpoints(kingside), Some((sq(b"e1"), sq(b"g1"))));
        let queenside = position.parse_uci("e1c1").expect("O-O-O");
        assert_eq!(move_endpoints(queenside), Some((sq(b"e1"), sq(b"c1"))));

        let start = Position::new();
        let e4 = start.parse_uci("e2e4").expect("e4");
        assert_eq!(move_endpoints(e4), Some((sq(b"e2"), sq(b"e4"))));
    }

    #[test]
    fn promotion_targets_are_highlighted_once_and_start_promotion() {
        let position =
            Position::from_fen("8/4P3/8/8/8/8/8/4K2k w - - 0 1").expect("valid promotion fen");
        let mut input = BoardInput::default();
        input.select(sq(b"e7"));
        assert_eq!(input.legal_targets(&position), vec![sq(b"e8")]);

        let action = input.try_move(&position, sq(b"e7"), sq(b"e8"));
        let BoardInputAction::PromotionStarted(pending) = action else {
            panic!("expected promotion to start");
        };
        assert_eq!(
            pending,
            PendingPromotion {
                from: sq(b"e7"),
                to: sq(b"e8"),
                color: Color::White,
            }
        );
        assert!(input.selected().is_none());
        assert_eq!(input.pending_promotion(), Some(pending));

        for role in PROMOTION_ROLES {
            let chess_move = position
                .find_move(sq(b"e7"), sq(b"e8"), Some(role))
                .expect("promotion move must exist");
            assert_eq!(chess_move.promotion(), Some(role));
        }
        assert!(position.find_move(sq(b"e7"), sq(b"e8"), None).is_none());

        // While a promotion is pending, the board ignores further pointer input.
        let other = BoardInput {
            pending_promotion: Some(pending),
            ..BoardInput::default()
        };
        assert_eq!(other.legal_targets(&position), Vec::new());
    }

    #[test]
    fn legal_targets_cover_normal_moves_and_castling() {
        let start = Position::new();
        let mut input = BoardInput::default();
        input.select(sq(b"e2"));
        let mut targets = input.legal_targets(&start);
        targets.sort_by_key(|square| square.to_u32());
        assert_eq!(targets, vec![sq(b"e3"), sq(b"e4")]);

        input.select(sq(b"g1"));
        let mut targets = input.legal_targets(&start);
        targets.sort_by_key(|square| square.to_u32());
        assert_eq!(targets, vec![sq(b"f3"), sq(b"h3")]);

        input.select(sq(b"e7"));
        assert!(input.legal_targets(&start).is_empty());

        let castling = Position::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").expect("fen");
        input.select(sq(b"e1"));
        let mut targets = input.legal_targets(&castling);
        targets.sort_by_key(|square| square.to_u32());
        // King moves plus both castles; castling targets are c1 and g1, never
        // the rook squares a1/h1, and the two castling moves collapse into one
        // highlight per destination.
        assert_eq!(
            targets,
            vec![
                sq(b"c1"),
                sq(b"d1"),
                sq(b"f1"),
                sq(b"g1"),
                sq(b"d2"),
                sq(b"e2"),
                sq(b"f2"),
            ]
        );
        assert!(!targets.contains(&sq(b"a1")));
        assert!(!targets.contains(&sq(b"h1")));
    }

    #[test]
    fn click_selection_and_illegal_targets_do_not_produce_moves() {
        let start = Position::new();
        let mut input = BoardInput::default();

        // Clicking an opponent piece with nothing selected does nothing.
        assert_eq!(
            input.handle_click(&start, sq(b"e7")),
            BoardInputAction::None
        );
        assert!(input.selected().is_none());

        // Selecting own piece, switching to another own piece, deselecting.
        assert_eq!(
            input.handle_click(&start, sq(b"e2")),
            BoardInputAction::None
        );
        assert_eq!(input.selected(), Some(sq(b"e2")));
        assert_eq!(
            input.handle_click(&start, sq(b"d2")),
            BoardInputAction::None
        );
        assert_eq!(input.selected(), Some(sq(b"d2")));
        assert_eq!(
            input.handle_click(&start, sq(b"d2")),
            BoardInputAction::None
        );
        assert!(input.selected().is_none());

        // Illegal destination clears the selection and yields no move.
        input.select(sq(b"e2"));
        assert_eq!(
            input.handle_click(&start, sq(b"e5")),
            BoardInputAction::None
        );
        assert!(input.selected().is_none());

        // Legal move is returned and clears the selection.
        input.select(sq(b"g1"));
        let action = input.handle_click(&start, sq(b"f3"));
        let BoardInputAction::Move(chess_move) = action else {
            panic!("expected a move");
        };
        assert_eq!(move_endpoints(chess_move), Some((sq(b"g1"), sq(b"f3"))));
        assert!(input.selected().is_none());
    }
}
