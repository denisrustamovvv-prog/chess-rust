//! Move history panel.

use chess_core::Game;
use egui::{Align, Layout, RichText, ScrollArea, Ui};

use crate::analysis::MoveClass;

/// Draws the move history panel for `game`.
///
/// Moves are shown in SAN notation, two plies per row (White, then Black),
/// with optional analysis annotations (`?!`, `?`, `??`) and click-to-jump.
/// Returns the clicked ply (1-based) when the user clicks a move.
pub fn show(
    ui: &mut Ui,
    game: &Game,
    annotations: Option<&[MoveClass]>,
    selected_ply: Option<usize>,
) -> Option<usize> {
    let history = game.history();
    let mut clicked_ply = None;

    ui.horizontal(|ui| {
        ui.strong("История ходов");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.weak(format!("Полуходов: {}", history.len()));
        });
    });
    ui.separator();

    if history.is_empty() {
        ui.add_space(8.0);
        ui.weak("Ходов пока нет — сделайте первый ход.");
        return None;
    }

    ScrollArea::vertical()
        .id_salt("chess_move_history_scroll")
        .stick_to_bottom(selected_ply.is_none())
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("chess_move_history_grid")
                .num_columns(3)
                .striped(true)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("№");
                    ui.strong("Белые");
                    ui.strong("Чёрные");
                    ui.end_row();

                    for (pair_index, pair) in history.chunks(2).enumerate() {
                        ui.monospace(RichText::new(format!("{}.", pair_index + 1)).weak());
                        let white_ply = pair_index * 2 + 1;
                        if show_move_cell(
                            ui,
                            pair[0].san(),
                            move_class_at(annotations, white_ply),
                            selected_ply == Some(white_ply),
                        ) {
                            clicked_ply = Some(white_ply);
                        }
                        if let Some(black_move) = pair.get(1) {
                            let black_ply = white_ply + 1;
                            if show_move_cell(
                                ui,
                                black_move.san(),
                                move_class_at(annotations, black_ply),
                                selected_ply == Some(black_ply),
                            ) {
                                clicked_ply = Some(black_ply);
                            }
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                });
        });

    clicked_ply
}

fn move_class_at(annotations: Option<&[MoveClass]>, ply: usize) -> MoveClass {
    annotations
        .and_then(|slice| slice.get(ply).copied())
        .unwrap_or_default()
}

fn show_move_cell(ui: &mut Ui, san: &str, class: MoveClass, selected: bool) -> bool {
    let text = match class {
        MoveClass::Clean => RichText::new(san).monospace(),
        MoveClass::Inaccuracy => RichText::new(format!("{san}{}", class.symbol()))
            .monospace()
            .color(ui.visuals().warn_fg_color),
        MoveClass::Mistake => RichText::new(format!("{san}{}", class.symbol()))
            .monospace()
            .color(egui::Color32::from_rgb(235, 145, 55)),
        MoveClass::Blunder => RichText::new(format!("{san}{}", class.symbol()))
            .monospace()
            .color(ui.visuals().error_fg_color),
    };
    let response = ui.selectable_label(selected, text);
    let response = if class != MoveClass::Clean {
        response.on_hover_text(class.label())
    } else {
        response
    };
    response.clicked()
}
