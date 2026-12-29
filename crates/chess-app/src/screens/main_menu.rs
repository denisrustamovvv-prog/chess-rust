//! Main menu screen.

use std::time::Duration;

use chess_engine::{DifficultyProfile, MAX_MOVE_TIME_MS, MIN_MOVE_TIME_MS};
use egui::{Align, Button, ComboBox, DragValue, FontId, Layout, RichText, Slider, Ui};

/// Human side selection when starting a game against Stockfish.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SideChoice {
    #[default]
    White,
    Black,
    Random,
}

impl SideChoice {
    pub const ALL: [SideChoice; 3] = [Self::White, Self::Black, Self::Random];

    pub const fn label(self) -> &'static str {
        match self {
            Self::White => "Белые",
            Self::Black => "Чёрные",
            Self::Random => "Случайный",
        }
    }
}

/// Clock preset for a new game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeControl {
    Bullet,
    Blitz,
    #[default]
    Rapid,
    Classical,
    Custom {
        minutes: u32,
        increment_secs: u32,
    },
}

impl TimeControl {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bullet => "Bullet (1+0)",
            Self::Blitz => "Blitz (3+2)",
            Self::Rapid => "Rapid (10+0)",
            Self::Classical => "Classical (30+0)",
            Self::Custom { .. } => "Пользовательский",
        }
    }

    pub const fn initial_duration(self) -> Duration {
        let minutes = match self {
            Self::Bullet => 1,
            Self::Blitz => 3,
            Self::Rapid => 10,
            Self::Classical => 30,
            Self::Custom { minutes, .. } => minutes,
        };
        Duration::from_secs(minutes as u64 * 60)
    }

    pub const fn increment(self) -> Duration {
        let secs = match self {
            Self::Blitz => 2,
            Self::Custom { increment_secs, .. } => increment_secs,
            Self::Bullet | Self::Rapid | Self::Classical => 0,
        };
        Duration::from_secs(secs as u64)
    }

    pub fn is_custom(self) -> bool {
        matches!(self, Self::Custom { .. })
    }
}

/// Action chosen in the main menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainMenuAction {
    /// Start a hot-seat game (both sides played by humans).
    StartHotSeat,
    /// Start a game against Stockfish using the selected side.
    StartVsEngine,
    /// Restore the last autosaved unfinished game.
    RestoreAutosave,
    /// Select human side for games against Stockfish.
    SetSide(SideChoice),
    /// Select clock preset / custom time control.
    SetTimeControl(TimeControl),
    /// Select a Stockfish difficulty preset.
    SetDifficulty(DifficultyProfile),
    /// Update the per-move search time limit in milliseconds.
    SetMoveTimeMs { ms: u64, persist: bool },
    /// Close the application.
    Quit,
}

fn difficulty_label(profile: DifficultyProfile) -> &'static str {
    match profile {
        DifficultyProfile::Beginner => "Новичок (Beginner)",
        DifficultyProfile::Easy => "Лёгкий (Easy)",
        DifficultyProfile::Medium => "Средний (Medium)",
        DifficultyProfile::Hard => "Сложный (Hard)",
        DifficultyProfile::Expert => "Эксперт (Expert)",
    }
}

/// Draws the main menu and returns the selected action, if any.
///
/// `engine_path` is only shown as a hint so the player knows which engine
/// binary will be launched when starting a game against Stockfish.
pub fn show(
    ui: &mut Ui,
    engine_path: &str,
    difficulty: DifficultyProfile,
    move_time_ms: u64,
    side_choice: SideChoice,
    time_control: TimeControl,
    has_autosave: bool,
) -> Option<MainMenuAction> {
    let mut action = None;
    let available = ui.available_size();

    ui.allocate_ui_with_layout(available, Layout::top_down(Align::Center), |ui| {
        ui.add_space((available.y * 0.08).max(16.0));

        ui.label(
            RichText::new('♞'.to_string())
                .font(FontId::proportional(76.0))
                .strong(),
        );
        ui.add_space(4.0);
        ui.heading(RichText::new("Rust Chess Desktop").size(36.0));
        ui.label(
            RichText::new("Шахматы на Rust · egui + eframe")
                .size(16.0)
                .weak(),
        );
        ui.add_space(24.0);

        let button_size = [300.0, 44.0];
        if has_autosave {
            if ui
                .add_sized(
                    button_size,
                    Button::new(RichText::new("Продолжить партию").size(16.0)),
                )
                .on_hover_text("Восстановить незаконченную автосохранённую партию")
                .clicked()
            {
                action = Some(MainMenuAction::RestoreAutosave);
            }
            ui.add_space(8.0);
        }
        if ui
            .add_sized(
                button_size,
                Button::new(RichText::new("Новая партия — два игрока").size(16.0)),
            )
            .on_hover_text("Игра на одном компьютере: белые и чёрные ходят по очереди")
            .clicked()
        {
            action = Some(MainMenuAction::StartHotSeat);
        }
        ui.add_space(8.0);
        if ui
            .add_sized(
                button_size,
                Button::new(RichText::new("Играть против Stockfish").size(16.0)),
            )
            .on_hover_text("Игра против движка выбранным цветом")
            .clicked()
        {
            action = Some(MainMenuAction::StartVsEngine);
        }
        ui.add_space(8.0);
        if ui
            .add_sized(button_size, Button::new(RichText::new("Выход").size(16.0)))
            .clicked()
        {
            action = Some(MainMenuAction::Quit);
        }

        ui.add_space(16.0);
        ui.group(|ui| {
            ui.set_max_width(360.0);
            ui.strong("Параметры партии");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Цвет (vs Stockfish):");
                ComboBox::from_id_salt("main_menu_side")
                    .selected_text(side_choice.label())
                    .show_ui(ui, |ui| {
                        for option in SideChoice::ALL {
                            if ui
                                .selectable_label(side_choice == option, option.label())
                                .clicked()
                                && option != side_choice
                            {
                                action = Some(MainMenuAction::SetSide(option));
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Контроль времени:");
                ComboBox::from_id_salt("main_menu_time_control")
                    .selected_text(time_control.label())
                    .show_ui(ui, |ui| {
                        let presets = [
                            TimeControl::Bullet,
                            TimeControl::Blitz,
                            TimeControl::Rapid,
                            TimeControl::Classical,
                            TimeControl::Custom {
                                minutes: 5,
                                increment_secs: 3,
                            },
                        ];
                        for preset in presets {
                            let selected = (preset.is_custom() && time_control.is_custom())
                                || preset == time_control;
                            if ui.selectable_label(selected, preset.label()).clicked() && !selected
                            {
                                action = Some(MainMenuAction::SetTimeControl(preset));
                            }
                        }
                    });
            });
            if let TimeControl::Custom {
                mut minutes,
                mut increment_secs,
            } = time_control
            {
                ui.horizontal(|ui| {
                    ui.label("Мин:");
                    let min_resp = ui.add(DragValue::new(&mut minutes).range(1..=180).speed(1.0));
                    ui.label("Добавл. (с):");
                    let inc_resp =
                        ui.add(DragValue::new(&mut increment_secs).range(0..=60).speed(1.0));
                    if min_resp.changed() || inc_resp.changed() {
                        action = Some(MainMenuAction::SetTimeControl(TimeControl::Custom {
                            minutes,
                            increment_secs,
                        }));
                    }
                });
            }
        });

        ui.add_space(12.0);
        ui.group(|ui| {
            ui.set_max_width(360.0);
            ui.strong("Настройки Stockfish");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Сложность:");
                ComboBox::from_id_salt("main_menu_difficulty")
                    .selected_text(difficulty_label(difficulty))
                    .show_ui(ui, |ui| {
                        for option in DifficultyProfile::ALL {
                            if ui
                                .selectable_label(difficulty == option, difficulty_label(option))
                                .clicked()
                                && option != difficulty
                            {
                                action = Some(MainMenuAction::SetDifficulty(option));
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Время хода:");
                let mut current_ms = move_time_ms;
                let response = ui.add(
                    Slider::new(&mut current_ms, MIN_MOVE_TIME_MS..=MAX_MOVE_TIME_MS)
                        .logarithmic(true)
                        .suffix(" мс"),
                );
                if response.changed() || response.drag_stopped() || response.lost_focus() {
                    let persist = response.drag_stopped() || response.lost_focus();
                    if current_ms != move_time_ms || persist {
                        action = Some(MainMenuAction::SetMoveTimeMs {
                            ms: current_ms,
                            persist,
                        });
                    }
                }
            });
            ui.label(
                RichText::new(
                    "Реальная сила зависит от версии Stockfish, оборудования и времени поиска.",
                )
                .small()
                .weak(),
            );
        });

        ui.add_space(12.0);
        ui.label(
            RichText::new(format!("Движок Stockfish: {engine_path}"))
                .small()
                .weak(),
        );
        ui.label(
            RichText::new("Путь к движку можно задать переменной окружения CHESS_STOCKFISH_PATH.")
                .small()
                .weak(),
        );
    });

    action
}
