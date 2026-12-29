//! Side-to-move indicator, Stockfish search status, and per-side turn timers.

use std::time::{Duration, Instant};

use chess_core::{Color, Game, GameStatus};
use egui::{Align, Color32, Frame, Layout, RichText, Sense, Stroke, Ui, vec2};

/// Stockfish search state displayed in the turn indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineSearchStatus {
    /// Hot-seat mode without an engine.
    NotUsed,
    /// Human player's turn; Stockfish is idle.
    WaitingForPlayer,
    /// Stockfish process is starting or finishing the UCI handshake.
    Starting,
    /// Stockfish is actively searching for the next move.
    Searching,
    /// Stockfish reported an error or could not be started.
    Error,
    /// The game has ended; engine search is inactive.
    Finished,
}

/// Tracks total thinking time per side and elapsed time for the current turn.
#[derive(Clone, Debug)]
pub struct TurnTimers {
    white_total: Duration,
    black_total: Duration,
    turn_started: Option<(Color, Instant)>,
}

/// Immutable point-in-time view of the turn timers for rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerSnapshot {
    /// Total elapsed time for White across the game.
    pub white_total: Duration,
    /// Total elapsed time for Black across the game.
    pub black_total: Duration,
    /// Elapsed time on the active turn (`Duration::ZERO` when the game is over).
    pub current_turn: Duration,
    /// Side whose clock is currently running, if the game is in progress.
    pub active_side: Option<Color>,
}

impl TurnTimers {
    /// Starts timing the opening turn (`initial_turn`) at `now`.
    pub fn new(initial_turn: Color, now: Instant) -> Self {
        Self {
            white_total: Duration::ZERO,
            black_total: Duration::ZERO,
            turn_started: Some((initial_turn, now)),
        }
    }

    /// Commits elapsed time for the previous turn and starts or stops the clock
    /// according to `next_turn` and `status`.
    pub fn on_turn_changed(&mut self, next_turn: Color, status: GameStatus, now: Instant) {
        if let Some((prev_turn, started_at)) = self.turn_started.take() {
            let elapsed = now.saturating_duration_since(started_at);
            match prev_turn {
                Color::White => self.white_total = self.white_total.saturating_add(elapsed),
                Color::Black => self.black_total = self.black_total.saturating_add(elapsed),
            }
        }
        if status.is_in_progress() {
            self.turn_started = Some((next_turn, now));
        }
    }

    /// Returns a consistent timer snapshot evaluated at `now`.
    pub fn snapshot(&self, now: Instant) -> TimerSnapshot {
        let (active_side, current_turn) = match self.turn_started {
            Some((side, started_at)) => (Some(side), now.saturating_duration_since(started_at)),
            None => (None, Duration::ZERO),
        };
        let white_total = match active_side {
            Some(Color::White) => self.white_total.saturating_add(current_turn),
            _ => self.white_total,
        };
        let black_total = match active_side {
            Some(Color::Black) => self.black_total.saturating_add(current_turn),
            _ => self.black_total,
        };
        TimerSnapshot {
            white_total,
            black_total,
            current_turn,
            active_side,
        }
    }
}

/// Formats a duration as `MM:SS` (or `H:MM:SS` once an hour is reached).
pub fn format_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Returns the primary queue headline describing whose turn it is or how the game ended.
pub fn turn_headline(turn: Color, status: GameStatus, engine_color: Option<Color>) -> String {
    match status {
        GameStatus::Checkmate => {
            let winner = match turn {
                Color::White => "победа чёрных",
                Color::Black => "победа белых",
            };
            format!("Мат — {winner}")
        }
        GameStatus::Stalemate => "Пат — ничья".to_owned(),
        GameStatus::Draw => "Ничья — партия окончена".to_owned(),
        GameStatus::InProgress | GameStatus::Check => match engine_color {
            Some(engine) if engine == turn => "Очередь: Stockfish (Чёрные)".to_owned(),
            Some(_) => "Ваша очередь (Белые)".to_owned(),
            None => match turn {
                Color::White => "Очередь: Белые".to_owned(),
                Color::Black => "Очередь: Чёрные".to_owned(),
            },
        },
    }
}

/// Returns a concise Russian status string for the Stockfish search state.
pub fn engine_status_text(status: EngineSearchStatus) -> &'static str {
    match status {
        EngineSearchStatus::NotUsed => "Режим: два игрока на одном компьютере",
        EngineSearchStatus::WaitingForPlayer => "Stockfish: ожидает вашего хода",
        EngineSearchStatus::Starting => "Stockfish: запуск движка…",
        EngineSearchStatus::Searching => "Stockfish: поиск лучшего хода…",
        EngineSearchStatus::Error => "Stockfish: ошибка поиска",
        EngineSearchStatus::Finished => "Stockfish: поиск остановлен",
    }
}

/// Draws the clear queue indicator, Stockfish search status, and turn timers.
pub fn show(
    ui: &mut Ui,
    game: &Game,
    status: GameStatus,
    engine_color: Option<Color>,
    engine_status: EngineSearchStatus,
    timers: &TimerSnapshot,
) {
    let turn = game.turn();
    let card_stroke = if engine_status == EngineSearchStatus::Error {
        Stroke::new(1.5, ui.visuals().error_fg_color)
    } else if status == GameStatus::Check {
        Stroke::new(1.5, ui.visuals().warn_fg_color)
    } else if status.is_in_progress() {
        Stroke::new(1.5, ui.visuals().selection.stroke.color)
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };

    Frame::group(ui.style()).stroke(card_stroke).show(ui, |ui| {
        ui.set_width(ui.available_width());

        ui.horizontal(|ui| {
            paint_side_dot(ui, turn);
            ui.label(
                RichText::new(turn_headline(turn, status, engine_color))
                    .size(16.0)
                    .strong(),
            );
        });

        if status == GameStatus::Check {
            ui.add_space(2.0);
            ui.colored_label(
                ui.visuals().warn_fg_color,
                RichText::new("ШАХ! Необходимо защитить короля.").strong(),
            );
        }

        ui.add_space(4.0);
        let status_text = engine_status_text(engine_status);
        match engine_status {
            EngineSearchStatus::Starting | EngineSearchStatus::Searching => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(status_text).strong());
                });
            }
            EngineSearchStatus::Error => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    RichText::new(status_text).strong(),
                );
            }
            EngineSearchStatus::WaitingForPlayer => {
                ui.label(RichText::new(status_text).small());
            }
            EngineSearchStatus::NotUsed | EngineSearchStatus::Finished => {
                ui.label(RichText::new(status_text).small().weak());
            }
        }
    });

    ui.add_space(6.0);

    ui.columns(2, |columns| {
        show_side_timer(
            &mut columns[0],
            Color::White,
            side_timer_label(Color::White, engine_color),
            timers.white_total,
            timers.active_side == Some(Color::White),
            status.is_in_progress(),
        );
        show_side_timer(
            &mut columns[1],
            Color::Black,
            side_timer_label(Color::Black, engine_color),
            timers.black_total,
            timers.active_side == Some(Color::Black),
            status.is_in_progress(),
        );
    });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.weak("Текущий ход:");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = RichText::new(format_duration(timers.current_turn)).monospace();
            if timers.active_side.is_some() {
                ui.label(text.strong());
            } else {
                ui.label(text.weak());
            }
        });
    });
}

fn side_timer_label(side: Color, engine_color: Option<Color>) -> &'static str {
    match (side, engine_color) {
        (Color::White, Some(Color::Black)) => "Вы · Белые",
        (Color::Black, Some(Color::Black)) => "Stockfish",
        (Color::White, Some(Color::White)) => "Stockfish",
        (Color::Black, Some(Color::White)) => "Вы · Чёрные",
        (Color::White, None) => "Белые",
        (Color::Black, None) => "Чёрные",
    }
}

fn paint_side_dot(ui: &mut Ui, side: Color) {
    let accent = match side {
        Color::White => Color32::from_rgb(245, 243, 235),
        Color::Black => Color32::from_rgb(38, 36, 34),
    };
    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), 6.5, accent);
    painter.circle_stroke(
        rect.center(),
        6.5,
        Stroke::new(1.5, ui.visuals().weak_text_color()),
    );
}

fn show_side_timer(
    ui: &mut Ui,
    side: Color,
    label: &str,
    elapsed: Duration,
    active: bool,
    in_progress: bool,
) {
    let stroke = if active {
        Stroke::new(1.5, ui.visuals().selection.stroke.color)
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };

    Frame::group(ui.style()).stroke(stroke).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            paint_side_dot(ui, side);
            if active {
                ui.strong(label);
            } else {
                ui.label(RichText::new(label).weak());
            }
        });
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let time_text = RichText::new(format_duration(elapsed))
                .monospace()
                .size(18.0);
            if active {
                ui.label(time_text.strong());
            } else {
                ui.label(time_text.weak());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if active {
                    ui.colored_label(
                        ui.visuals().selection.stroke.color,
                        RichText::new("● ход").small().strong(),
                    );
                } else if in_progress {
                    ui.label(RichText::new("пауза").small().weak());
                } else {
                    ui.label(RichText::new("итог").small().weak());
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_duration_renders_minutes_and_hours() {
        assert_eq!(format_duration(Duration::from_secs(0)), "00:00");
        assert_eq!(format_duration(Duration::from_secs(9)), "00:09");
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(3661)), "1:01:01");
    }

    #[test]
    fn turn_timers_accumulate_per_side_and_freeze_when_game_ends() {
        let t0 = Instant::now();
        let mut timers = TurnTimers::new(Color::White, t0);

        let t1 = t0 + Duration::from_secs(4);
        let snap1 = timers.snapshot(t1);
        assert_eq!(snap1.active_side, Some(Color::White));
        assert_eq!(snap1.white_total, Duration::from_secs(4));
        assert_eq!(snap1.black_total, Duration::ZERO);
        assert_eq!(snap1.current_turn, Duration::from_secs(4));

        timers.on_turn_changed(Color::Black, GameStatus::InProgress, t1);
        let t2 = t1 + Duration::from_secs(7);
        let snap2 = timers.snapshot(t2);
        assert_eq!(snap2.active_side, Some(Color::Black));
        assert_eq!(snap2.white_total, Duration::from_secs(4));
        assert_eq!(snap2.black_total, Duration::from_secs(7));
        assert_eq!(snap2.current_turn, Duration::from_secs(7));

        timers.on_turn_changed(Color::White, GameStatus::Checkmate, t2);
        let t3 = t2 + Duration::from_secs(10);
        let snap3 = timers.snapshot(t3);
        assert_eq!(snap3.active_side, None);
        assert_eq!(snap3.white_total, Duration::from_secs(4));
        assert_eq!(snap3.black_total, Duration::from_secs(7));
        assert_eq!(snap3.current_turn, Duration::ZERO);

        // Undoing from game-over resumes the clock for the active side.
        timers.on_turn_changed(Color::White, GameStatus::InProgress, t3);
        let t4 = t3 + Duration::from_secs(3);
        let snap4 = timers.snapshot(t4);
        assert_eq!(snap4.active_side, Some(Color::White));
        assert_eq!(snap4.white_total, Duration::from_secs(7));
        assert_eq!(snap4.black_total, Duration::from_secs(7));
        assert_eq!(snap4.current_turn, Duration::from_secs(3));
    }

    #[test]
    fn turn_headline_and_engine_status_cover_queue_states() {
        assert_eq!(
            turn_headline(Color::White, GameStatus::InProgress, Some(Color::Black)),
            "Ваша очередь (Белые)"
        );
        assert_eq!(
            turn_headline(Color::Black, GameStatus::Check, Some(Color::Black)),
            "Очередь: Stockfish (Чёрные)"
        );
        assert_eq!(
            turn_headline(Color::Black, GameStatus::InProgress, None),
            "Очередь: Чёрные"
        );
        assert_eq!(
            turn_headline(Color::White, GameStatus::Checkmate, Some(Color::Black)),
            "Мат — победа чёрных"
        );
        assert_eq!(
            engine_status_text(EngineSearchStatus::Searching),
            "Stockfish: поиск лучшего хода…"
        );
        assert_eq!(
            engine_status_text(EngineSearchStatus::WaitingForPlayer),
            "Stockfish: ожидает вашего хода"
        );
    }
}
