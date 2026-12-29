//! Game-over overlay shown when the game ends.

use chess_core::{Color, Game, GameStatus, Piece, Role};
use egui::{Context, Id, Modal, RichText, Sense, vec2};

use crate::board::{BoardPalette, paint_piece};

/// Reason a game ended outside normal board rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// The given side ran out of time.
    Timeout(Color),
    /// The given side resigned.
    Resigned(Color),
    /// Both sides agreed to a draw.
    DrawAgreed,
}

/// Action chosen on the game-over screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameOverAction {
    /// Start a new game with the same mode.
    Rematch,
    /// Return to the main menu.
    BackToMenu,
    /// Close the overlay and inspect the final position.
    Review,
}

/// Title and explanation for a finished game, or `None` while it is running.
///
/// `side_to_move` is the side to move in the final position: in checkmate it
/// is the losing side.
pub fn headline(status: GameStatus, side_to_move: Color) -> Option<(String, String)> {
    match status {
        GameStatus::Checkmate => {
            let (title, detail) = match side_to_move {
                Color::White => ("Мат! 0–1", "Победа чёрных"),
                Color::Black => ("Мат! 1–0", "Победа белых"),
            };
            Some((title.to_owned(), detail.to_owned()))
        }
        GameStatus::Stalemate => Some((
            "Пат — ничья".to_owned(),
            "У стороны, которая должна ходить, нет допустимых ходов.".to_owned(),
        )),
        GameStatus::Draw => Some((
            "Ничья".to_owned(),
            "Недостаточно материала, правило 50 ходов или троекратное повторение.".to_owned(),
        )),
        GameStatus::InProgress | GameStatus::Check => None,
    }
}

/// Shows the game-over modal for a finished game (including timeout, resign,
/// and draw by agreement).
///
/// Returns `None` while the game is still in progress or while the player is
/// reviewing the position (overlay dismissed). Closing the modal with Escape
/// or a click on the backdrop counts as [`GameOverAction::Review`].
pub fn show_modal(
    ctx: &Context,
    game: &Game,
    status: GameStatus,
    end_reason: Option<EndReason>,
    palette: &BoardPalette,
) -> Option<GameOverAction> {
    let (title, detail, winner) = match end_reason {
        Some(EndReason::Timeout(Color::White)) => (
            "Время истекло! 0–1".to_owned(),
            "Победа чёрных".to_owned(),
            Some(Color::Black),
        ),
        Some(EndReason::Timeout(Color::Black)) => (
            "Время истекло! 1–0".to_owned(),
            "Победа белых".to_owned(),
            Some(Color::White),
        ),
        Some(EndReason::Resigned(Color::White)) => (
            "Сдача! 0–1".to_owned(),
            "Белые сдались — победа чёрных".to_owned(),
            Some(Color::Black),
        ),
        Some(EndReason::Resigned(Color::Black)) => (
            "Сдача! 1–0".to_owned(),
            "Чёрные сдались — победа белых".to_owned(),
            Some(Color::White),
        ),
        Some(EndReason::DrawAgreed) => (
            "Ничья".to_owned(),
            "Ничья по соглашению сторон.".to_owned(),
            None,
        ),
        None => {
            let (title, detail) = headline(status, game.turn())?;
            let winner = (status == GameStatus::Checkmate).then(|| game.turn().other());
            (title, detail, winner)
        }
    };
    let mut action = None;

    let modal = Modal::new(Id::unique("chess_game_over_modal")).show(ctx, |ui| {
        ui.set_min_width(360.0);
        ui.vertical_centered(|ui| {
            if let Some(winner) = winner {
                let (rect, _) = ui.allocate_exact_size(vec2(68.0, 68.0), Sense::hover());
                paint_piece(
                    ui.painter(),
                    rect.center(),
                    58.0,
                    Piece {
                        color: winner,
                        role: Role::King,
                    },
                    palette,
                    1.0,
                );
            } else {
                ui.label(RichText::new("½–½").size(44.0).strong());
            }

            ui.add_space(4.0);
            ui.heading(RichText::new(title).size(30.0));
            ui.label(RichText::new(detail).size(16.0));
            ui.add_space(6.0);
            ui.weak(format!("Сделано ходов: {}", game.history().len()));
            ui.add_space(16.0);

            let button_size = [260.0, 40.0];
            if ui
                .add_sized(button_size, egui::Button::new("Ещё раз"))
                .clicked()
            {
                action = Some(GameOverAction::Rematch);
            }
            ui.add_space(6.0);
            if ui
                .add_sized(button_size, egui::Button::new("Разобрать позицию"))
                .clicked()
            {
                action = Some(GameOverAction::Review);
            }
            ui.add_space(6.0);
            if ui
                .add_sized(button_size, egui::Button::new("В главное меню"))
                .clicked()
            {
                action = Some(GameOverAction::BackToMenu);
            }
            ui.add_space(4.0);
        });
    });

    if action.is_some() {
        return action;
    }
    if modal.should_close() {
        return Some(GameOverAction::Review);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headline_describes_checkmate_for_both_colours() {
        assert_eq!(
            headline(GameStatus::Checkmate, Color::White),
            Some(("Мат! 0–1".to_owned(), "Победа чёрных".to_owned()))
        );
        assert_eq!(
            headline(GameStatus::Checkmate, Color::Black),
            Some(("Мат! 1–0".to_owned(), "Победа белых".to_owned()))
        );
    }

    #[test]
    fn headline_is_none_while_game_continues() {
        assert!(headline(GameStatus::InProgress, Color::White).is_none());
        assert!(headline(GameStatus::Check, Color::Black).is_none());
        assert!(headline(GameStatus::Stalemate, Color::White).is_some());
        assert!(headline(GameStatus::Draw, Color::White).is_some());
    }
}
