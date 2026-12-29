//! Top menu bar with game, view, and sound actions.

use egui::{Button, MenuBar, RichText, Slider, Ui};

use crate::board::BoardTheme;

/// Actions triggered from the top menu bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    /// Start a new hot-seat game.
    NewHotSeat,
    /// Start a new game against Stockfish.
    NewVsEngine,
    /// Open the PGN import modal.
    ImportPgn,
    /// Export the current game to a PGN file.
    ExportPgn,
    /// Open or close the game analysis panel.
    ToggleAnalysis,
    /// Leave the current game and return to the main menu.
    BackToMenu,
    /// Flip the board orientation.
    FlipBoard,
    /// Show or hide board coordinates.
    ToggleCoordinates,
    /// Enable or disable piece glide animations.
    ToggleAnimation,
    /// Switch between the dark and light themes.
    ToggleTheme,
    /// Select a board colour theme.
    SetBoardTheme(BoardTheme),
    /// Mute or unmute sound effects.
    ToggleSound,
    /// Adjust sound volume (0..=100%).
    SetVolume { percent: u8, persist: bool },
    /// Close the application.
    Quit,
}

/// State shown in the top menu bar.
#[derive(Clone, Copy, Debug)]
pub struct MenuState {
    /// Whether a game screen is currently open.
    pub in_game: bool,
    /// Whether the game analysis panel is open.
    pub analysis_open: bool,
    /// Whether the board is shown from Black's perspective.
    pub flipped: bool,
    /// Whether file/rank coordinates are visible on the board.
    pub show_coordinates: bool,
    /// Whether piece glide animations are enabled.
    pub animation_enabled: bool,
    /// Whether the dark theme is active.
    pub dark_theme: bool,
    /// Selected board colour theme.
    pub board_theme: BoardTheme,
    /// Whether sound is muted by the user.
    pub muted: bool,
    /// Current sound volume in `0..=100`.
    pub volume_percent: u8,
    /// Whether audio playback is unavailable (silent fallback).
    pub audio_fallback: bool,
}

/// Draws the top menu bar and returns the selected action, if any.
pub fn show(ui: &mut Ui, state: &MenuState) -> Option<MenuAction> {
    MenuBar::new()
        .ui(ui, |ui| {
            let mut action = None;

            ui.menu_button("Партия", |ui| {
                if ui
                    .button("Новая партия — два игрока")
                    .on_hover_text("Новая партия (Ctrl+N)")
                    .clicked()
                {
                    action = Some(MenuAction::NewHotSeat);
                    ui.close();
                }
                if ui
                    .button("Новая партия против Stockfish")
                    .on_hover_text("Новая партия (Ctrl+N)")
                    .clicked()
                {
                    action = Some(MenuAction::NewVsEngine);
                    ui.close();
                }
                ui.separator();
                if ui.button("Импорт PGN…").clicked() {
                    action = Some(MenuAction::ImportPgn);
                    ui.close();
                }
                if ui
                    .add_enabled(state.in_game, Button::new("Экспорт PGN в файл"))
                    .clicked()
                {
                    action = Some(MenuAction::ExportPgn);
                    ui.close();
                }
                let analysis_label = if state.analysis_open {
                    "Скрыть анализ партии"
                } else {
                    "Анализ партии"
                };
                if ui
                    .add_enabled(state.in_game, Button::new(analysis_label))
                    .clicked()
                {
                    action = Some(MenuAction::ToggleAnalysis);
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(state.in_game, Button::new("В главное меню"))
                    .clicked()
                {
                    action = Some(MenuAction::BackToMenu);
                    ui.close();
                }
                ui.separator();
                if ui.button("Выход").clicked() {
                    action = Some(MenuAction::Quit);
                    ui.close();
                }
            });

            ui.menu_button("Вид", |ui| {
                let flip_label = if state.flipped {
                    "Перевернуть доску (сейчас: чёрные снизу)"
                } else {
                    "Перевернуть доску (сейчас: белые снизу)"
                };
                if ui
                    .button(flip_label)
                    .on_hover_text("Перевернуть доску (F)")
                    .clicked()
                {
                    action = Some(MenuAction::FlipBoard);
                    ui.close();
                }
                let coords_label = if state.show_coordinates {
                    "Скрыть координаты"
                } else {
                    "Показать координаты"
                };
                if ui.button(coords_label).clicked() {
                    action = Some(MenuAction::ToggleCoordinates);
                    ui.close();
                }
                let anim_label = if state.animation_enabled {
                    "Выключить анимацию ходов"
                } else {
                    "Включить анимацию ходов"
                };
                if ui
                    .button(anim_label)
                    .on_hover_text("Плавное перемещение фигур при ходе")
                    .clicked()
                {
                    action = Some(MenuAction::ToggleAnimation);
                    ui.close();
                }
                let theme_label = if state.dark_theme {
                    "Переключить на светлую тему"
                } else {
                    "Переключить на тёмную тему"
                };
                if ui.button(theme_label).clicked() {
                    action = Some(MenuAction::ToggleTheme);
                    ui.close();
                }
                ui.separator();
                ui.menu_button("Тема доски", |ui| {
                    for theme in BoardTheme::ALL {
                        if ui
                            .selectable_label(state.board_theme == theme, theme.label())
                            .clicked()
                            && theme != state.board_theme
                        {
                            action = Some(MenuAction::SetBoardTheme(theme));
                            ui.close();
                        }
                    }
                });
            });

            ui.menu_button("Звук", |ui| {
                let label = if state.muted {
                    "Включить звук"
                } else {
                    "Выключить звук"
                };
                if ui.button(label).clicked() {
                    action = Some(MenuAction::ToggleSound);
                    ui.close();
                }
                ui.horizontal(|ui| {
                    ui.label("Громкость:");
                    let mut percent = state.volume_percent;
                    let response = ui.add(Slider::new(&mut percent, 0..=100).suffix("%"));
                    if response.changed() || response.drag_stopped() || response.lost_focus() {
                        let persist = response.drag_stopped() || response.lost_focus();
                        if percent != state.volume_percent || persist {
                            action = Some(MenuAction::SetVolume { percent, persist });
                        }
                    }
                });
                if state.audio_fallback {
                    ui.separator();
                    ui.weak("Аудиовыход недоступен — тихий режим");
                }
            });

            if state.audio_fallback {
                ui.label(RichText::new("аудио: тихий режим").small().weak());
            } else if state.muted {
                ui.label(RichText::new("звук выключен").small().weak());
            }

            action
        })
        .inner
}
