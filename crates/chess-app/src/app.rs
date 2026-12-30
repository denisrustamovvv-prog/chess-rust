//! Application state and screen orchestration.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chess_audio::{AudioController, RodioBackend, SoundCatalog, SoundEvent};
use chess_core::{Color, Game, GameStatus, Move, Piece, Square};
use chess_data::{
    AppSettings, GameResult, export_fen, export_pgn, load_or_default_settings, parse_pgn,
    read_to_string, save_settings, write_atomic,
};
use chess_engine::{
    DifficultyProfile, EngineConfig, GoParams, Info, MAX_MOVE_TIME_MS, MIN_MOVE_TIME_MS, Score,
    SearchRequest, config::DEFAULT_SEARCH_TIMEOUT,
};
use egui::{Align, Context, Id, Layout, Modal, RichText, ScrollArea, TextEdit, Theme, Ui, vec2};

use crate::analysis::{self, AnalysisAction, AnalysisState};
use crate::board::{
    BoardOptions, BoardPalette, BoardTheme, MoveAnimation, show_board, show_promotion_modal,
};
use crate::engine_worker::{EngineEvent, EngineWorker, Generation};
use crate::input::{BoardInput, BoardInputAction, move_endpoints};
use crate::menu::{MenuAction, MenuState, show as show_menu};
use crate::screens::game_over::{EndReason, GameOverAction, show_modal as show_game_over};
use crate::screens::history;
use crate::screens::main_menu::{MainMenuAction, SideChoice, TimeControl, show as show_main_menu};
use crate::screens::turn_indicator::{self, EngineSearchStatus, TurnTimers};

/// Environment variable that overrides the Stockfish executable path.
const ENGINE_PATH_ENV: &str = "CHESS_STOCKFISH_PATH";
/// Default TOML file storing persistent application settings.
const SETTINGS_FILE: &str = "settings.toml";
/// Default file path for PGN export/import.
const DEFAULT_PGN_PATH: &str = "saved_game.pgn";
/// File path used to autosave the active unfinished game on exit.
const AUTOSAVE_FILE: &str = "autosave.pgn";
/// Extra headroom added to `search_timeout` on top of the configured move time.
const SEARCH_TIMEOUT_MARGIN_MS: u64 = 5_000;
/// How often the GUI polls the engine worker while it is busy.
const ENGINE_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Repaint interval used to refresh chess clocks during an active game.
const CLOCK_TICK_INTERVAL: Duration = Duration::from_millis(200);
/// Threshold below which a remaining clock is highlighted in red.
const LOW_TIME_THRESHOLD: Duration = Duration::from_secs(30);
/// Default piece glide animation duration when enabled.
const DEFAULT_ANIMATION_MS: u32 = 140;

/// Simple per-side chess clock with increment support tracked on the GUI thread.
struct GameClock {
    white: Duration,
    black: Duration,
    increment: Duration,
    last_tick: Instant,
}

impl GameClock {
    fn new(control: TimeControl) -> Self {
        let initial = control.initial_duration();
        Self {
            white: initial,
            black: initial,
            increment: control.increment(),
            last_tick: Instant::now(),
        }
    }

    fn remaining(&self, color: Color) -> Duration {
        match color {
            Color::White => self.white,
            Color::Black => self.black,
        }
    }

    fn on_move_played(&mut self, mover: Color) {
        if self.increment.is_zero() {
            return;
        }
        let slot = match mover {
            Color::White => &mut self.white,
            Color::Black => &mut self.black,
        };
        *slot = slot.saturating_add(self.increment);
    }

    fn tick(&mut self, active: Color, now: Instant) -> Option<Color> {
        let elapsed = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        let slot = match active {
            Color::White => &mut self.white,
            Color::Black => &mut self.black,
        };
        *slot = slot.saturating_sub(elapsed);
        slot.is_zero().then_some(active)
    }

    fn reset_tick(&mut self, now: Instant) {
        self.last_tick = now;
    }
}
/// How often the GUI refreshes while a game timer is running.
const TIMER_REPAINT_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    MainMenu,
    Game,
}

/// Game mode selected for the current session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameMode {
    /// Both sides are played by humans on one computer.
    HotSeat,
    /// Human vs Stockfish, storing the colour played by the engine.
    VsEngine(Color),
}

impl GameMode {
    /// Colour played by the engine, if this mode uses one.
    pub const fn engine_color(self) -> Option<Color> {
        match self {
            Self::HotSeat => None,
            Self::VsEngine(color) => Some(color),
        }
    }
}

/// State of one game on the game screen.
struct GameSession {
    game: Game,
    mode: GameMode,
    /// Session id; engine events for other generations are ignored.
    generation: Generation,
    board: BoardInput,
    /// True while a search request is in flight on the engine thread.
    searching: bool,
    /// True while the engine is starting or searching (UI "thinking" state).
    thinking: bool,
    /// Chess clock for both sides.
    clock: GameClock,
    /// Reason the game ended outside normal board rules (timeout, resign, draw).
    end_reason: Option<EndReason>,
    /// Pending draw offer in local 2-player mode, storing the offering side.
    draw_offer_from: Option<Color>,
    /// Whether the player dismissed the game-over modal to review the board.
    game_over_dismissed: bool,
    /// Per-side and current-move elapsed timers.
    timers: TurnTimers,
    /// Active piece glide animation, if any.
    move_animation: Option<MoveAnimation>,
}

/// The desktop application.
pub struct ChessApp {
    screen: Screen,
    session: Option<GameSession>,
    flipped: bool,
    board_theme: BoardTheme,
    side_choice: SideChoice,
    time_control: TimeControl,
    autosave_path: PathBuf,
    autosave_available: bool,

    engine: Option<EngineWorker>,
    engine_ready: bool,
    engine_name: Option<String>,
    engine_error: Option<String>,
    resolved_engine_path: Option<PathBuf>,
    last_engine_info: Option<Info>,
    last_error: Option<String>,
    engine_config: EngineConfig,
    settings: AppSettings,
    settings_path: PathBuf,

    pgn_modal_open: bool,
    pgn_input: String,
    pgn_file_path: String,
    pgn_modal_error: Option<String>,

    analysis: AnalysisState,

    audio: AudioController,
    generation_counter: Generation,
    notice: Option<String>,
}

impl ChessApp {
    /// Creates the application inside an eframe creation context.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = vec2(8.0, 6.0);
            style.spacing.button_padding = vec2(10.0, 5.0);
        });

        ensure_engines_dirs();
        let settings_path = PathBuf::from(SETTINGS_FILE);
        let settings = load_settings_or_default(&settings_path);
        let board_theme = BoardTheme::from_setting(&settings.board_theme);
        let autosave_path = PathBuf::from(AUTOSAVE_FILE);
        let autosave_available = has_valid_autosave(&autosave_path);
        let mut engine_config = engine_config_from_env();
        let resolved_engine_path = discover_stockfish(explicit_engine_path_env().as_deref());
        if let Some(ref path) = resolved_engine_path {
            tracing::info!(path = %path.display(), "discovered Stockfish binary");
            engine_config.binary_path = path.clone();
        }
        sync_engine_config(&mut engine_config, &settings);
        let mut audio = AudioController::new(SoundCatalog::default(), Box::new(RodioBackend::new()));
        audio.set_muted(!settings.sound_enabled);
        audio.set_volume(f32::from(settings.sound_volume) / 100.0);
        Self {
            screen: Screen::MainMenu,
            session: None,
            flipped: false,
            board_theme,
            side_choice: SideChoice::default(),
            time_control: TimeControl::default(),
            autosave_path,
            autosave_available,
            engine: None,
            engine_ready: false,
            engine_name: None,
            engine_error: None,
            resolved_engine_path,
            last_engine_info: None,
            last_error: None,
            engine_config,
            settings,
            settings_path,
            pgn_modal_open: false,
            pgn_input: String::new(),
            pgn_file_path: DEFAULT_PGN_PATH.to_owned(),
            pgn_modal_error: None,
            analysis: AnalysisState::default(),
            audio,
            generation_counter: 0,
            notice: None,
        }
    }

    fn next_generation(&mut self) -> Generation {
        self.generation_counter = self.generation_counter.wrapping_add(1);
        self.generation_counter
    }

    fn handle_menu_action(&mut self, action: MenuAction, ctx: &Context) {
        match action {
            MenuAction::NewHotSeat => self.start_game(GameMode::HotSeat, ctx),
            MenuAction::NewVsEngine => {
                let engine_color = resolve_engine_color(self.side_choice);
                self.start_game(GameMode::VsEngine(engine_color), ctx);
            }
            MenuAction::ImportPgn => {
                self.pgn_modal_open = true;
                self.pgn_modal_error = None;
            }
            MenuAction::ExportPgn => self.export_pgn_file(),
            MenuAction::ToggleAnalysis => {
                if self.analysis.open {
                    self.analysis.cancel_and_reset();
                    self.analysis.open = false;
                } else {
                    self.analysis.open = true;
                    if let Some(session) = self.session.as_ref() {
                        self.analysis.selected_ply = Some(session.game.history().len());
                    }
                }
            }
            MenuAction::BackToMenu => self.go_to_menu(),
            MenuAction::FlipBoard => {
                self.flipped = !self.flipped;
                if let Some(session) = self.session.as_mut() {
                    session.move_animation = None;
                }
            }
            MenuAction::ToggleCoordinates => {
                self.settings.show_coordinates = !self.settings.show_coordinates;
                self.save_settings_best_effort();
            }
            MenuAction::ToggleAnimation => {
                if self.settings.animation_ms > 0 {
                    self.settings.animation_ms = 0;
                    if let Some(session) = self.session.as_mut() {
                        session.move_animation = None;
                    }
                } else {
                    self.settings.animation_ms = DEFAULT_ANIMATION_MS;
                }
                self.save_settings_best_effort();
            }
            MenuAction::ToggleTheme => {
                let next = if ctx.theme() == Theme::Dark {
                    Theme::Light
                } else {
                    Theme::Dark
                };
                ctx.set_theme(next);
                tracing::info!(?next, "theme changed");
            }
            MenuAction::SetBoardTheme(theme) => {
                self.board_theme = theme;
                self.settings.board_theme = theme.as_str().to_owned();
                self.save_settings_best_effort();
                tracing::info!(?theme, "board theme changed");
            }
            MenuAction::ToggleSound => {
                let muted = self.audio.toggle_muted();
                self.settings.sound_enabled = !muted;
                self.save_settings_best_effort();
                tracing::info!(muted, "sound toggled");
            }
            MenuAction::SetVolume { percent, persist } => {
                let clamped = percent.min(100);
                self.audio.set_volume(f32::from(clamped) / 100.0);
                self.settings.sound_volume = clamped;
                if persist {
                    self.save_settings_best_effort();
                }
            }
            MenuAction::Quit => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn save_settings_best_effort(&self) {
        if let Err(error) = save_settings(&self.settings_path, &self.settings) {
            tracing::warn!(
                path = %self.settings_path.display(),
                %error,
                "failed to save settings"
            );
        }
    }

    fn set_difficulty(&mut self, profile: DifficultyProfile) {
        self.settings.engine_difficulty = profile.as_str().to_owned();
        self.settings.engine_move_time_ms = profile.default_move_time_ms();
        sync_engine_config(&mut self.engine_config, &self.settings);
        if let Some(worker) = &self.engine {
            worker.set_difficulty(profile);
        }
        self.save_settings_best_effort();
    }

    fn set_move_time_ms(&mut self, ms: u64, persist: bool) {
        self.settings.engine_move_time_ms = ms.clamp(MIN_MOVE_TIME_MS, MAX_MOVE_TIME_MS);
        sync_engine_config(&mut self.engine_config, &self.settings);
        if persist {
            self.save_settings_best_effort();
        }
    }

    fn handle_main_menu_action(&mut self, action: MainMenuAction, ctx: &Context) {
        match action {
            MainMenuAction::StartHotSeat => self.start_game(GameMode::HotSeat, ctx),
            MainMenuAction::StartVsEngine => {
                let engine_color = resolve_engine_color(self.side_choice);
                self.start_game(GameMode::VsEngine(engine_color), ctx);
            }
            MainMenuAction::RestoreAutosave => self.restore_autosave(ctx),
            MainMenuAction::SetSide(side) => self.side_choice = side,
            MainMenuAction::SetTimeControl(tc) => self.time_control = tc,
            MainMenuAction::SetDifficulty(profile) => self.set_difficulty(profile),
            MainMenuAction::SetMoveTimeMs { ms, persist } => self.set_move_time_ms(ms, persist),
            MainMenuAction::Quit => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn start_game(&mut self, mode: GameMode, ctx: &Context) {
        self.cancel_engine_search();
        self.analysis.cancel_and_reset();
        self.analysis.open = false;
        self.engine_error = None;
        self.last_engine_info = None;
        self.notice = None;
        self.clear_autosave();
        self.flipped = matches!(mode, GameMode::VsEngine(Color::White));

        let generation = self.next_generation();
        self.session = Some(GameSession {
            game: Game::new(),
            mode,
            generation,
            board: BoardInput::default(),
            searching: false,
            thinking: false,
            clock: GameClock::new(self.time_control),
            end_reason: None,
            draw_offer_from: None,
            game_over_dismissed: false,
            timers: TurnTimers::new(Color::White, Instant::now()),
            move_animation: None,
        });
        self.screen = Screen::Game;
        tracing::info!(?mode, time_control = ?self.time_control, "new game started");

        if matches!(mode, GameMode::VsEngine(_)) {
            sync_engine_config(&mut self.engine_config, &self.settings);
            self.save_settings_best_effort();
            if let Some(worker) = &self.engine {
                worker.set_difficulty(self.engine_config.difficulty);
                worker.new_game();
            }
            self.maybe_start_engine_move(ctx);
        }
        ctx.request_repaint();
    }

    fn go_to_menu(&mut self) {
        self.cancel_engine_search();
        self.analysis.cancel_and_reset();
        self.analysis.open = false;
        self.session = None;
        self.screen = Screen::MainMenu;
        self.notice = None;
    }

    /// Invalidates the current search generation and asks the engine to stop.
    fn cancel_engine_search(&mut self) {
        let generation = self.next_generation();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let had_search = session.searching;
        session.searching = false;
        session.thinking = false;
        session.generation = generation;
        if had_search && let Some(worker) = &self.engine {
            worker.cancel();
        }
    }

    fn resolve_engine_path(&mut self) -> Option<PathBuf> {
        if let Some(ref path) = self.resolved_engine_path
            && path.is_file()
        {
            return Some(path.clone());
        }
        let discovered = discover_stockfish(explicit_engine_path_env().as_deref());
        if let Some(ref path) = discovered {
            self.engine_config.binary_path = path.clone();
        }
        self.resolved_engine_path = discovered.clone();
        discovered
    }

    fn spawn_engine(&mut self) {
        self.engine_ready = false;
        let Some(path) = self.resolve_engine_path() else {
            let text = "Stockfish не найден автоматически. Укажите путь в переменной окружения CHESS_STOCKFISH_PATH или поместите stockfish.exe в папку engines/ и нажмите «Повторить запуск движка».".to_owned();
            tracing::warn!("Stockfish executable not found in any search location");
            self.engine = None;
            self.last_error = Some(text.clone());
            self.engine_error = Some(text);
            return;
        };
        self.engine_config.binary_path = path.clone();
        match EngineWorker::spawn(self.engine_config.clone()) {
            Ok(worker) => {
                tracing::info!(path = %path.display(), "starting chess engine");
                self.engine = Some(worker);
            }
            Err(error) => {
                let text = format!("Не удалось запустить поток движка: {error}");
                self.engine = None;
                self.last_error = Some(text.clone());
                self.engine_error = Some(text);
            }
        }
    }

    /// Starts the engine if needed and sends a search when it is the engine's turn.
    fn maybe_start_engine_move(&mut self, ctx: &Context) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let engine_turn = session.mode.engine_color() == Some(session.game.turn())
            && session.game.status().is_in_progress()
            && session.end_reason.is_none();
        if !engine_turn || session.searching || self.engine_error.is_some() {
            return;
        }

        if let Some(session) = self.session.as_mut() {
            session.thinking = true;
        }
        if self.engine.is_none() {
            self.spawn_engine();
        }
        if self.engine_error.is_some() {
            if let Some(session) = self.session.as_mut() {
                session.thinking = false;
            }
            return;
        }
        if !self.engine_ready {
            // Search is sent again when `EngineEvent::Ready` arrives.
            return;
        }

        let generation = self.next_generation();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.generation = generation;
        session.searching = true;
        let request = SearchRequest::from_game(
            &session.game,
            GoParams::movetime(self.engine_config.move_time_ms),
        );
        let sent = self
            .engine
            .as_mut()
            .is_some_and(|worker| worker.request_search(generation, request));
        if !sent {
            session.searching = false;
            session.thinking = false;
            self.engine = None;
            self.engine_ready = false;
            self.engine_error = Some("Не удалось отправить запрос движку.".to_owned());
        }
        ctx.request_repaint_after(ENGINE_POLL_INTERVAL);
    }

    fn retry_engine(&mut self, ctx: &Context) {
        if !self.engine.as_ref().is_some_and(EngineWorker::is_alive) {
            self.engine = None;
            self.engine_ready = false;
            self.resolved_engine_path = None;
        }
        self.engine_error = None;
        self.last_error = None;
        self.maybe_start_engine_move(ctx);
        ctx.request_repaint();
    }

    fn poll_engine_events(&mut self, ctx: &Context) {
        let Some(worker) = self.engine.as_ref() else {
            return;
        };
        let events = worker.poll_events();
        let mut worker_failed = false;
        let mut engine_move: Option<(Generation, String)> = None;

        for event in events {
            match event {
                EngineEvent::Ready { name } => {
                    tracing::info!(?name, "chess engine is ready");
                    self.engine_ready = true;
                    self.engine_error = None;
                    if name.is_some() {
                        self.engine_name = name;
                    }
                }
                EngineEvent::Unavailable { message } => {
                    tracing::warn!(%message, "chess engine is unavailable");
                    self.engine_ready = false;
                    let text = format!("Stockfish недоступен: {message}");
                    self.last_error = Some(text.clone());
                    self.engine_error = Some(text);
                    worker_failed = true;
                    if let Some(session) = self.session.as_mut() {
                        session.searching = false;
                        session.thinking = false;
                    }
                }
                EngineEvent::SearchFinished { generation, result } => {
                    let Some(session) = self.session.as_mut() else {
                        continue;
                    };
                    if session.generation != generation || !session.searching {
                        tracing::debug!(generation, "ignoring stale engine result");
                        continue;
                    }
                    session.searching = false;
                    session.thinking = false;
                    if let Some(info) = result
                        .info
                        .iter()
                        .rev()
                        .find(|info| info.score.is_some() || info.depth.is_some())
                    {
                        self.last_engine_info = Some(info.clone());
                    }
                    match result.best_move {
                        Some(best_move) => engine_move = Some((generation, best_move)),
                        None => {
                            let text = "Stockfish не вернул ход (пустой bestmove).".to_owned();
                            self.last_error = Some(text.clone());
                            self.engine_error = Some(text);
                        }
                    }
                }
                EngineEvent::SearchFailed {
                    generation,
                    message,
                } => {
                    let Some(session) = self.session.as_mut() else {
                        continue;
                    };
                    if session.generation != generation || !session.searching {
                        continue;
                    }
                    session.searching = false;
                    session.thinking = false;
                    tracing::warn!(%message, "engine search failed");
                    let text = format!("Ошибка поиска Stockfish: {message}");
                    self.last_error = Some(text.clone());
                    self.engine_error = Some(text);
                }
                EngineEvent::Stopped { generation } => {
                    if let Some(session) = self.session.as_mut()
                        && session.generation == generation
                    {
                        session.searching = false;
                        session.thinking = false;
                    }
                }
            }
        }

        if worker_failed {
            // The worker thread exited after reporting the failure.
            self.engine = None;
        }

        if let Some((generation, uci)) = engine_move {
            let parsed = self.session.as_ref().and_then(|session| {
                let matches = session.generation == generation
                    && session.mode.engine_color() == Some(session.game.turn())
                    && session.game.status().is_in_progress()
                    && session.end_reason.is_none();
                if matches {
                    session.game.position().parse_uci(&uci).ok()
                } else {
                    None
                }
            });
            match parsed {
                Some(chess_move) => {
                    tracing::debug!(%uci, "applying engine move");
                    self.apply_move(chess_move, ctx);
                }
                None => {
                    tracing::warn!(%uci, "engine returned an illegal or stale move");
                    self.engine_error =
                        Some(format!("Stockfish предложил некорректный ход: {uci}"));
                }
            }
        }

        self.maybe_start_engine_move(ctx);
    }

    fn apply_move(&mut self, chess_move: Move, ctx: &Context) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let mover = session.game.turn();
        let before = session.game.status();
        let endpoints = move_endpoints(chess_move);
        if let Err(error) = session.game.play(chess_move) {
            tracing::warn!(%error, "failed to apply move");
            self.audio.play(SoundEvent::Error);
            return;
        }
        session.board.clear();
        session.draw_offer_from = None;
        session.game_over_dismissed = false;
        session.clock.on_move_played(mover);
        if let Some((from, to)) = endpoints
            && let Some(piece) = session.game.position().piece_at(to)
        {
            start_move_animation(session, from, to, piece, self.settings.animation_ms);
        }
        session
            .timers
            .on_turn_changed(session.game.turn(), session.game.status(), Instant::now());
        self.notice = None;

        let status = session.game.status();
        session.clock.reset_tick(Instant::now());
        let sound = if status.is_over() {
            SoundEvent::GameOver
        } else if status == GameStatus::Check {
            SoundEvent::Check
        } else if chess_move.is_castle() {
            SoundEvent::Castling
        } else if chess_move.is_capture() {
            SoundEvent::Capture
        } else {
            SoundEvent::Move
        };
        let outcome = self.audio.play(sound);
        tracing::debug!(?before, ?status, event = %sound, ?outcome, "move applied");

        let engine_turn = session.mode.engine_color() == Some(session.game.turn())
            && status.is_in_progress()
            && session.end_reason.is_none();
        if engine_turn {
            self.maybe_start_engine_move(ctx);
        }
    }

    fn undo_move(&mut self, ctx: &Context) {
        self.cancel_engine_search();
        self.notice = None;
        let generation = self.next_generation();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.end_reason.is_some() {
            return;
        }

        let mut last_undone_move = None;
        match session.mode {
            GameMode::HotSeat => {
                let Some(entry) = session.game.undo() else {
                    return;
                };
                last_undone_move = Some(entry.chess_move());
            }
            GameMode::VsEngine(engine_color) => {
                // Rewind back to the human's turn.
                let human_color = engine_color.other();
                let plies = if session.game.turn() == human_color {
                    2
                } else {
                    1
                };
                let mut undone = 0;
                for _ in 0..plies {
                    let Some(entry) = session.game.undo() else {
                        break;
                    };
                    last_undone_move = Some(entry.chess_move());
                    undone += 1;
                }
                if undone == 0 {
                    return;
                }
            }
        }

        if let Some(chess_move) = last_undone_move
            && let Some((from, to)) = move_endpoints(chess_move)
            && let Some(piece) = session.game.position().piece_at(from)
        {
            start_move_animation(session, to, from, piece, self.settings.animation_ms);
        } else {
            session.move_animation = None;
        }

        session.board.clear();
        session.draw_offer_from = None;
        session.game_over_dismissed = false;
        session.generation = generation;
        session
            .timers
            .on_turn_changed(session.game.turn(), session.game.status(), Instant::now());
        self.maybe_start_engine_move(ctx);
        ctx.request_repaint();
    }

    fn redo_move(&mut self, ctx: &Context) {
        self.cancel_engine_search();
        self.notice = None;
        let generation = self.next_generation();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.end_reason.is_some() {
            return;
        }
        let Some(entry) = session.game.redo() else {
            return;
        };
        let redone_move = entry.chess_move();
        if let Some((from, to)) = move_endpoints(redone_move)
            && let Some(piece) = session.game.position().piece_at(to)
        {
            start_move_animation(session, from, to, piece, self.settings.animation_ms);
        } else {
            session.move_animation = None;
        }
        session.board.clear();
        session.draw_offer_from = None;
        session.game_over_dismissed = false;
        session.generation = generation;
        session
            .timers
            .on_turn_changed(session.game.turn(), session.game.status(), Instant::now());
        self.maybe_start_engine_move(ctx);
        ctx.request_repaint();
    }

    fn resign_game(&mut self, ctx: &Context) {
        let Some(loser) = self.session.as_mut().and_then(|session| {
            if !session.game.status().is_in_progress() || session.end_reason.is_some() {
                return None;
            }
            let loser = match session.mode {
                GameMode::HotSeat => session.game.turn(),
                GameMode::VsEngine(engine_color) => engine_color.other(),
            };
            session.end_reason = Some(EndReason::Resigned(loser));
            session.draw_offer_from = None;
            session.game_over_dismissed = false;
            Some(loser)
        }) else {
            return;
        };
        tracing::info!(?loser, "game resigned");
        self.cancel_engine_search();
        self.audio.play(SoundEvent::GameOver);
        ctx.request_repaint();
    }

    fn offer_draw(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if !session.game.status().is_in_progress() || session.end_reason.is_some() {
            return;
        }
        match session.mode {
            GameMode::HotSeat => {
                session.draw_offer_from = Some(session.game.turn());
                self.notice = Some("Предложена ничья — ожидание ответа.".to_owned());
            }
            GameMode::VsEngine(_) => {
                self.notice = Some("Stockfish отклонил предложение ничьей.".to_owned());
            }
        }
    }

    fn accept_draw(&mut self, ctx: &Context) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.draw_offer_from.is_none() || session.end_reason.is_some() {
            return;
        }
        session.draw_offer_from = None;
        session.end_reason = Some(EndReason::DrawAgreed);
        session.game_over_dismissed = false;
        self.notice = None;
        tracing::info!("draw agreed");
        self.cancel_engine_search();
        self.audio.play(SoundEvent::GameOver);
        ctx.request_repaint();
    }

    fn decline_draw(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.draw_offer_from = None;
        }
        self.notice = Some("Предложение ничьей отклонено.".to_owned());
    }

    fn copy_fen(&mut self, ctx: &Context) {
        if let Some(session) = self.session.as_ref() {
            let fen = export_fen(session.game.position());
            ctx.copy_text(fen);
            self.notice = Some("FEN скопирован в буфер обмена".to_owned());
        }
    }

    fn build_pgn(&self, session: &GameSession) -> String {
        let mut headers = BTreeMap::new();
        headers.insert("Event".to_owned(), "Rust Chess Desktop".to_owned());
        headers.insert("Site".to_owned(), "Local".to_owned());
        headers.insert("Date".to_owned(), "????.??.??".to_owned());
        headers.insert("Round".to_owned(), "-".to_owned());
        let engine_name = self
            .engine_name
            .clone()
            .unwrap_or_else(|| "Stockfish".to_owned());
        let (white, black) = match session.mode {
            GameMode::HotSeat => ("Игрок 1".to_owned(), "Игрок 2".to_owned()),
            GameMode::VsEngine(Color::Black) => ("Игрок".to_owned(), engine_name),
            GameMode::VsEngine(Color::White) => (engine_name, "Игрок".to_owned()),
        };
        headers.insert("White".to_owned(), white);
        headers.insert("Black".to_owned(), black);
        let result = game_result(&session.game, session.end_reason);
        export_pgn(&session.game, headers, result)
    }

    fn copy_pgn(&mut self, ctx: &Context) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let pgn = self.build_pgn(session);
        ctx.copy_text(pgn);
        self.notice = Some("PGN скопирован в буфер обмена".to_owned());
    }

    fn export_pgn_file(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let pgn = self.build_pgn(session);
        let path = PathBuf::from(self.pgn_file_path.trim());
        match write_atomic(&path, &pgn) {
            Ok(()) => {
                self.notice = Some(format!("PGN сохранён: {}", path.display()));
                self.last_error = None;
            }
            Err(error) => {
                let message = format!("Ошибка сохранения PGN: {error}");
                tracing::warn!(%error, path = %path.display(), "failed to export PGN");
                self.last_error = Some(message);
                self.audio.play(SoundEvent::Error);
            }
        }
    }

    fn save_autosave_if_active(&self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if session.game.history().is_empty()
            || !session.game.status().is_in_progress()
            || session.end_reason.is_some()
        {
            return;
        }
        let pgn = self.build_pgn(session);
        if let Err(error) = write_atomic(&self.autosave_path, &pgn) {
            tracing::warn!(path = %self.autosave_path.display(), %error, "failed to autosave game");
        }
    }

    fn clear_autosave(&mut self) {
        self.autosave_available = false;
        if self.autosave_path.exists()
            && let Err(error) = std::fs::remove_file(&self.autosave_path)
        {
            tracing::debug!(path = %self.autosave_path.display(), %error, "could not remove autosave file");
        }
    }

    fn restore_autosave(&mut self, ctx: &Context) {
        let contents = match read_to_string(&self.autosave_path) {
            Ok(text) => text,
            Err(error) => {
                let message = format!("Не удалось прочитать автосохранение: {error}");
                self.autosave_available = false;
                self.last_error = Some(message);
                return;
            }
        };
        if let Err(message) = self.import_pgn_from_text(&contents, ctx) {
            self.autosave_available = false;
            self.last_error = Some(format!("Автосохранение повреждено: {message}"));
            return;
        }
        self.autosave_available = false;
        self.notice = Some("Партия восстановлена".to_owned());
    }

    fn import_pgn_from_text(&mut self, text: &str, ctx: &Context) -> Result<(), String> {
        let game = import_pgn_game(text)?;
        self.cancel_engine_search();
        self.analysis.cancel_and_reset();
        self.analysis.open = false;
        self.engine_error = None;
        self.last_engine_info = None;
        let next_turn = game.turn();
        let next_status = game.status();
        let generation = self.next_generation();
        self.session = Some(GameSession {
            game,
            mode: GameMode::HotSeat,
            generation,
            board: BoardInput::default(),
            searching: false,
            thinking: false,
            clock: GameClock::new(self.time_control),
            end_reason: None,
            draw_offer_from: None,
            game_over_dismissed: false,
            timers: TurnTimers::new(next_turn, Instant::now()),
            move_animation: None,
        });
        if let Some(session) = self.session.as_mut() {
            session
                .timers
                .on_turn_changed(next_turn, next_status, Instant::now());
        }
        self.flipped = false;
        self.screen = Screen::Game;
        self.pgn_modal_open = false;
        self.pgn_modal_error = None;
        self.last_error = None;
        self.notice = Some("PGN импортирован".to_owned());
        ctx.request_repaint();
        Ok(())
    }

    fn show_pgn_modal(&mut self, ctx: &Context) {
        if !self.pgn_modal_open {
            return;
        }
        let mut import_clicked = false;
        let mut load_file_clicked = false;
        let mut close_clicked = false;

        let modal = Modal::new(Id::unique("chess_pgn_import_modal")).show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.heading("Импорт PGN");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Файл:");
                ui.text_edit_singleline(&mut self.pgn_file_path);
                if ui.button("Прочитать").clicked() {
                    load_file_clicked = true;
                }
            });
            ui.add_space(6.0);
            ui.label("Или вставьте текст PGN:");
            ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut self.pgn_input)
                        .desired_rows(8)
                        .desired_width(f32::INFINITY)
                        .code_editor(),
                );
            });
            if let Some(err) = &self.pgn_modal_error {
                ui.add_space(4.0);
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Загрузить PGN").clicked() {
                    import_clicked = true;
                }
                if ui.button("Отмена").clicked() {
                    close_clicked = true;
                }
            });
        });

        if load_file_clicked {
            let path = PathBuf::from(self.pgn_file_path.trim());
            match read_to_string(&path) {
                Ok(contents) => {
                    self.pgn_input = contents;
                    self.pgn_modal_error = None;
                }
                Err(error) => {
                    let message = format!("Не удалось прочитать файл: {error}");
                    self.pgn_modal_error = Some(message.clone());
                    self.last_error = Some(message);
                    self.audio.play(SoundEvent::Error);
                }
            }
        }
        if import_clicked {
            let text = self.pgn_input.clone();
            if let Err(message) = self.import_pgn_from_text(&text, ctx) {
                self.pgn_modal_error = Some(message.clone());
                self.last_error = Some(message);
                self.audio.play(SoundEvent::Error);
            }
        }
        if close_clicked || modal.should_close() {
            self.pgn_modal_open = false;
            self.pgn_modal_error = None;
        }
    }

    fn is_modal_open(&self) -> bool {
        if self.pgn_modal_open {
            return true;
        }
        self.session.as_ref().is_some_and(|session| {
            session.board.pending_promotion().is_some()
                || ((session.game.status().is_over() || session.end_reason.is_some())
                    && !session.game_over_dismissed)
        })
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() || self.is_modal_open() {
            return;
        }
        let (undo, redo, flip, new_game) = ctx.input(|input| {
            let cmd = input.modifiers.command;
            let shift = input.modifiers.shift;
            let alt = input.modifiers.alt;
            let redo = (cmd && input.key_pressed(egui::Key::Y))
                || (cmd && shift && input.key_pressed(egui::Key::Z));
            let undo = cmd && !shift && input.key_pressed(egui::Key::Z);
            let flip = !cmd && !alt && input.key_pressed(egui::Key::F);
            let new_game = cmd && !shift && input.key_pressed(egui::Key::N);
            (undo, redo, flip, new_game)
        });

        if flip {
            self.flipped = !self.flipped;
            if let Some(session) = self.session.as_mut() {
                session.move_animation = None;
            }
        }
        if new_game {
            let mode = match self.session.as_ref().map(|session| session.mode) {
                Some(GameMode::VsEngine(_)) => {
                    GameMode::VsEngine(resolve_engine_color(self.side_choice))
                }
                Some(GameMode::HotSeat) | None => GameMode::HotSeat,
            };
            self.start_game(mode, ctx);
            return;
        }
        if self.screen != Screen::Game {
            return;
        }
        if redo {
            self.redo_move(ctx);
        } else if undo {
            self.undo_move(ctx);
        }
    }

    fn show_status_bar(&mut self, ui: &mut Ui) {
        let engine_state = if self.engine_error.is_some() {
            "Движок: ошибка"
        } else if self.is_engine_busy() {
            if self.engine_ready {
                "Движок: поиск…"
            } else {
                "Движок: запуск…"
            }
        } else if self.engine_ready {
            "Движок: готов"
        } else if self.resolved_engine_path.is_some() {
            "Движок: найден"
        } else {
            "Движок: не найден"
        };

        let tooltip = {
            let mut lines = Vec::new();
            match &self.engine_name {
                Some(name) if self.engine_ready => lines.push(format!("{engine_state} ({name})")),
                _ => lines.push(engine_state.to_owned()),
            }
            if let Some(path) = &self.resolved_engine_path {
                lines.push(format!("Путь: {}", path.display()));
            } else {
                lines.push(
                    "Stockfish не найден. Поместите stockfish.exe в engines/ или задайте CHESS_STOCKFISH_PATH."
                        .to_owned(),
                );
            }
            lines.join("\n")
        };

        let mut clear_error = false;
        ui.horizontal(|ui| {
            let label = match &self.engine_name {
                Some(name) if self.engine_ready => format!("{engine_state} ({name})"),
                _ => engine_state.to_owned(),
            };
            ui.label(RichText::new(label).small())
                .on_hover_text(tooltip);

            if let Some(info) = &self.last_engine_info {
                let mut parts = Vec::new();
                if let Some(depth) = info.depth {
                    parts.push(format!("глубина {depth}"));
                }
                if let Some(score) = info.score {
                    parts.push(format!("оценка {}", format_eval_score(score)));
                }
                if !parts.is_empty() {
                    ui.separator();
                    ui.label(RichText::new(parts.join(" · ")).small().weak());
                }
            }

            if let Some(error) = &self.last_error {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text("Скрыть ошибку")
                        .clicked()
                    {
                        clear_error = true;
                    }
                    ui.colored_label(ui.visuals().error_fg_color, RichText::new(error).small());
                });
            }
        });
        if clear_error {
            self.last_error = None;
        }
    }

    fn tick_clock(&mut self, ctx: &Context) {
        let expired = if let Some(session) = self.session.as_mut() {
            if session.game.status().is_in_progress() && session.end_reason.is_none() {
                let loser = session.clock.tick(session.game.turn(), Instant::now());
                if let Some(color) = loser {
                    session.end_reason = Some(EndReason::Timeout(color));
                    session.draw_offer_from = None;
                    session.game_over_dismissed = false;
                }
                loser
            } else {
                session.clock.reset_tick(Instant::now());
                None
            }
        } else {
            return;
        };

        if let Some(loser) = expired {
            tracing::info!(?loser, "clock expired");
            self.cancel_engine_search();
            self.audio.play(SoundEvent::GameOver);
            ctx.request_repaint();
        } else if self
            .session
            .as_ref()
            .is_some_and(|s| s.game.status().is_in_progress() && s.end_reason.is_none())
        {
            ctx.request_repaint_after(CLOCK_TICK_INTERVAL);
        }
    }

    fn is_engine_busy(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.thinking || session.searching)
    }

    fn engine_search_status(&self, session: &GameSession) -> EngineSearchStatus {
        if session.mode == GameMode::HotSeat {
            return EngineSearchStatus::NotUsed;
        }
        if !session.game.status().is_in_progress() {
            return EngineSearchStatus::Finished;
        }
        if self.engine_error.is_some() {
            return EngineSearchStatus::Error;
        }
        if session.searching {
            return EngineSearchStatus::Searching;
        }
        if session.thinking || session.game.turn() == Color::Black {
            return if self.engine_ready {
                EngineSearchStatus::Searching
            } else {
                EngineSearchStatus::Starting
            };
        }
        EngineSearchStatus::WaitingForPlayer
    }

    fn show_game(&mut self, ui: &mut Ui, ctx: &Context, palette: &BoardPalette) {
        let mut undo_requested = false;
        let mut redo_requested = false;
        let mut resign_requested = false;
        let mut offer_draw_requested = false;
        let mut accept_draw_requested = false;
        let mut decline_draw_requested = false;
        let mut retry_requested = false;
        let mut show_result_requested = false;
        let mut copy_fen_requested = false;
        let mut copy_pgn_requested = false;

        let mut clicked_history_ply = None;
        let mut analysis_action = AnalysisAction::None;

        if self.analysis.open
            && let Some(session) = self.session.as_ref()
        {
            let total_plies = session.game.history().len();
            egui::Panel::bottom("chess_analysis_panel")
                .resizable(true)
                .default_size(220.0)
                .min_size(180.0)
                .show(ui, |ui| {
                    analysis_action = analysis::show_panel(ui, &mut self.analysis, total_plies);
                });
        }

        egui::Panel::right("chess_side_panel")
            .resizable(true)
            .default_size(310.0)
            .min_size(270.0)
            .max_size(440.0)
            .show(ui, |ui| {
                let Some(session) = self.session.as_ref() else {
                    return;
                };
                let status = session.game.status();
                let engine_status = self.engine_search_status(session);
                let timers = session.timers.snapshot(Instant::now());
                turn_indicator::show(
                    ui,
                    &session.game,
                    status,
                    session.mode.engine_color(),
                    engine_status,
                    &timers,
                );

                if let Some(error) = &self.engine_error {
                    ui.add_space(4.0);
                    ui.colored_label(ui.visuals().error_fg_color, error);
                    if ui.button("Повторить запуск движка").clicked() {
                        retry_requested = true;
                    }
                }

                let is_over = status.is_over() || session.end_reason.is_some();
                if is_over && session.game_over_dismissed {
                    ui.add_space(4.0);
                    if ui.button("Показать итог партии").clicked() {
                        show_result_requested = true;
                    }
                }

                if let Some(offer_from) = session.draw_offer_from
                    && !is_over
                {
                    let who = match offer_from {
                        Color::White => "Белые",
                        Color::Black => "Чёрные",
                    };
                    ui.add_space(4.0);
                    ui.group(|ui| {
                        ui.label(format!("{who} предлагают ничью"));
                        ui.horizontal(|ui| {
                            if ui.button("Принять").clicked() {
                                accept_draw_requested = true;
                            }
                            if ui.button("Отклонить").clicked() {
                                decline_draw_requested = true;
                            }
                        });
                    });
                }

                ui.add_space(6.0);
                ui.separator();
                let (top_color, bottom_color) = if self.flipped {
                    (Color::White, Color::Black)
                } else {
                    (Color::Black, Color::White)
                };
                show_clock_row(
                    ui,
                    top_color,
                    session.clock.remaining(top_color),
                    !is_over && session.game.turn() == top_color,
                );
                show_clock_row(
                    ui,
                    bottom_color,
                    session.clock.remaining(bottom_color),
                    !is_over && session.game.turn() == bottom_color,
                );

                ui.add_space(4.0);
                ui.separator();

                let footer_height = 136.0;
                let history_height = (ui.available_height() - footer_height).max(90.0);
                let annotations = self.analysis.annotations();
                let selected_ply = if self.analysis.open {
                    self.analysis.selected_ply
                } else {
                    None
                };
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), history_height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        clicked_history_ply =
                            history::show(ui, &session.game, annotations, selected_ply);
                    },
                );

                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !is_over && session.game.can_undo(),
                            egui::Button::new("Отменить"),
                        )
                        .on_hover_text("Отменить ход (Ctrl+Z)")
                        .clicked()
                    {
                        undo_requested = true;
                    }
                    if ui
                        .add_enabled(
                            !is_over && session.game.can_redo(),
                            egui::Button::new("Повторить"),
                        )
                        .on_hover_text("Повторить ход (Ctrl+Y)")
                        .clicked()
                    {
                        redo_requested = true;
                    }
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!is_over, egui::Button::new("Сдаться"))
                        .clicked()
                    {
                        resign_requested = true;
                    }
                    if ui
                        .add_enabled(
                            !is_over && session.draw_offer_from.is_none(),
                            egui::Button::new("Предложить ничью"),
                        )
                        .clicked()
                    {
                        offer_draw_requested = true;
                    }
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    if ui.button("Копировать FEN").clicked() {
                        copy_fen_requested = true;
                    }
                    if ui.button("Копировать PGN").clicked() {
                        copy_pgn_requested = true;
                    }
                });
                if let Some(notice) = &self.notice {
                    ui.add_space(2.0);
                    ui.label(RichText::new(notice).small().weak());
                }
            });

        let mut board_action = BoardInputAction::None;
        let flipped = self.flipped;
        let show_coordinates = self.settings.show_coordinates;
        let preview_ply = if self.analysis.open {
            self.analysis.selected_ply
        } else {
            None
        };
        egui::CentralPanel::default().show(ui, |ui| {
            let Some(session) = self.session.as_mut() else {
                return;
            };
            let history_len = session.game.history().len();
            let viewing_history = preview_ply.filter(|&ply| ply < history_len);
            let status = session.game.status();
            let engine_turn = session.mode.engine_color() == Some(session.game.turn());
            if let Some(ply) = viewing_history {
                let preview_pos = if ply == 0 {
                    session.game.initial_position()
                } else {
                    session.game.history()[ply - 1].position_after()
                };
                let last_move = (ply > 0)
                    .then(|| move_endpoints(session.game.history()[ply - 1].chess_move()))
                    .flatten();
                let options = BoardOptions {
                    flipped,
                    show_coordinates,
                    interactive: false,
                    last_move,
                    check_square: preview_pos
                        .is_check()
                        .then(|| preview_pos.board().king_of(preview_pos.turn()))
                        .flatten(),
                    animation: None,
                };
                show_board(ui, preview_pos, &mut session.board, &options, palette);
            } else {
                let options = BoardOptions {
                    flipped,
                    show_coordinates,
                    interactive: !status.is_over()
                        && session.end_reason.is_none()
                        && !session.thinking
                        && !engine_turn,
                    last_move: session
                        .game
                        .last_move()
                        .and_then(|entry| move_endpoints(entry.chess_move())),
                    check_square: check_square(&session.game, status),
                    animation: session.move_animation,
                };
                board_action = show_board(
                    ui,
                    session.game.position(),
                    &mut session.board,
                    &options,
                    palette,
                );
            }
        });

        let mut promotion_move: Option<Move> = None;
        if let Some(session) = self.session.as_mut() {
            let pending = session.board.pending_promotion();
            let chosen = show_promotion_modal(ctx, &mut session.board, palette);
            if let (Some(pending), Some(role)) = (pending, chosen) {
                match session
                    .game
                    .position()
                    .find_move(pending.from, pending.to, Some(role))
                {
                    Some(chess_move) => {
                        session.board.finish_promotion();
                        promotion_move = Some(chess_move);
                    }
                    None => session.board.cancel_promotion(),
                }
            }
        }

        if let Some(chess_move) = promotion_move {
            self.apply_move(chess_move, ctx);
        } else if let BoardInputAction::Move(chess_move) = board_action {
            self.apply_move(chess_move, ctx);
        }

        let mut game_over_action = None;
        if let Some(session) = self.session.as_ref() {
            let status = session.game.status();
            if (status.is_over() || session.end_reason.is_some()) && !session.game_over_dismissed {
                game_over_action =
                    show_game_over(ctx, &session.game, status, session.end_reason, palette);
            }
        }
        match game_over_action {
            Some(GameOverAction::Rematch) => {
                let mode = match self.session.as_ref().map(|session| session.mode) {
                    Some(GameMode::VsEngine(_)) => {
                        GameMode::VsEngine(resolve_engine_color(self.side_choice))
                    }
                    Some(GameMode::HotSeat) | None => GameMode::HotSeat,
                };
                self.start_game(mode, ctx);
            }
            Some(GameOverAction::BackToMenu) => self.go_to_menu(),
            Some(GameOverAction::Review) => {
                if let Some(session) = self.session.as_mut() {
                    session.game_over_dismissed = true;
                }
            }
            None => {}
        }

        if show_result_requested && let Some(session) = self.session.as_mut() {
            session.game_over_dismissed = false;
        }
        if undo_requested {
            self.undo_move(ctx);
        }
        if redo_requested {
            self.redo_move(ctx);
        }
        if resign_requested {
            self.resign_game(ctx);
        }
        if offer_draw_requested {
            self.offer_draw();
        }
        if accept_draw_requested {
            self.accept_draw(ctx);
        }
        if decline_draw_requested {
            self.decline_draw();
        }
        if retry_requested {
            self.retry_engine(ctx);
        }
        if copy_fen_requested {
            self.copy_fen(ctx);
        }
        if let Some(ply) = clicked_history_ply {
            self.analysis.open = true;
            self.analysis.selected_ply = Some(ply);
        }
        match analysis_action {
            AnalysisAction::None => {}
            AnalysisAction::Start => {
                if let Some(path) = self.resolve_engine_path() {
                    let mut config = self.engine_config.clone();
                    config.binary_path = path;
                    if let Some(session) = self.session.as_ref() {
                        self.analysis.start(&session.game, config);
                    }
                } else {
                    self.analysis.error = Some(
                        "Stockfish не найден. Укажите CHESS_STOCKFISH_PATH или поместите stockfish.exe в engines/."
                            .to_owned(),
                    );
                }
            }
            AnalysisAction::Stop => self.analysis.stop(),
            AnalysisAction::Close => {
                self.analysis.cancel_and_reset();
                self.analysis.open = false;
            }
            AnalysisAction::SelectPly(ply) => {
                self.analysis.selected_ply = Some(ply);
            }
        }
        if copy_pgn_requested {
            self.copy_pgn(ctx);
        }
    }
}

impl eframe::App for ChessApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        self.poll_engine_events(&ctx);
        self.analysis.poll();
        self.tick_clock(&ctx);

        let menu_state = MenuState {
            in_game: self.screen == Screen::Game,
            analysis_open: self.analysis.open,
            flipped: self.flipped,
            show_coordinates: self.settings.show_coordinates,
            animation_enabled: self.settings.animation_ms > 0,
            dark_theme: ctx.theme() == Theme::Dark,
            board_theme: self.board_theme,
            muted: self.audio.is_muted(),
            volume_percent: self.settings.sound_volume,
            audio_fallback: self.audio.fallback_active(),
        };
        let menu_action = egui::Panel::top("chess_top_bar")
            .show(ui, |ui| show_menu(ui, &menu_state))
            .inner;
        if let Some(action) = menu_action {
            self.handle_menu_action(action, &ctx);
        }

        egui::Panel::bottom("chess_status_bar").show(ui, |ui| {
            self.show_status_bar(ui);
        });

        let palette = BoardPalette::for_board_theme(self.board_theme);
        match self.screen {
            Screen::MainMenu => {
                let engine_path = self.engine_config.binary_path.display().to_string();
                let difficulty = self.engine_config.difficulty;
                let move_time_ms = self.engine_config.move_time_ms;
                let side_choice = self.side_choice;
                let time_control = self.time_control;
                let has_autosave = self.autosave_available;
                let action = egui::CentralPanel::default()
                    .show(ui, |ui| {
                        show_main_menu(
                            ui,
                            &engine_path,
                            difficulty,
                            move_time_ms,
                            side_choice,
                            time_control,
                            has_autosave,
                        )
                    })
                    .inner;
                if let Some(action) = action {
                    self.handle_main_menu_action(action, &ctx);
                }
            }
            Screen::Game => self.show_game(ui, &ctx, &palette),
        }

        self.show_pgn_modal(&ctx);
        self.handle_shortcuts(&ctx);

        if self.is_engine_busy() || self.analysis.running {
            ctx.request_repaint_after(ENGINE_POLL_INTERVAL);
        } else if self.screen == Screen::Game
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.game.status().is_in_progress())
        {
            ctx.request_repaint_after(TIMER_REPAINT_INTERVAL);
        }
    }
}

impl Drop for ChessApp {
    fn drop(&mut self) {
        self.analysis.cancel_and_reset();
        self.save_autosave_if_active();
    }
}

fn start_move_animation(
    session: &mut GameSession,
    from: Square,
    to: Square,
    piece: Piece,
    animation_ms: u32,
) {
    if animation_ms == 0 || from == to {
        session.move_animation = None;
        return;
    }
    session.move_animation = Some(MoveAnimation {
        from,
        to,
        piece,
        started_at: Instant::now(),
        duration: Duration::from_millis(u64::from(animation_ms)),
    });
}

fn has_valid_autosave(path: &Path) -> bool {
    let Ok(contents) = read_to_string(path) else {
        return false;
    };
    match import_pgn_game(&contents) {
        Ok(game) => !game.history().is_empty() && game.status().is_in_progress(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "ignoring corrupt autosave file");
            false
        }
    }
}

fn ensure_engines_dirs() {
    let exe_engines = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("engines")));
    let cwd_engines = std::env::current_dir().ok().map(|dir| dir.join("engines"));
    for dir in [exe_engines, cwd_engines].into_iter().flatten() {
        if !dir.exists()
            && let Err(error) = std::fs::create_dir_all(&dir)
        {
            tracing::debug!(path = %dir.display(), %error, "could not create engines directory");
        }
    }
}

fn explicit_engine_path_env() -> Option<PathBuf> {
    std::env::var_os(ENGINE_PATH_ENV)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

fn discover_stockfish(explicit: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    let path_var = std::env::var_os("PATH");
    discover_stockfish_in(
        explicit,
        exe_dir.as_deref(),
        cwd.as_deref(),
        &common_windows_stockfish_dirs(),
        path_var.as_deref(),
    )
}

fn discover_stockfish_in(
    explicit: Option<&Path>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
    system_dirs: &[PathBuf],
    path_var: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    // 1. Explicit path if set and valid.
    if let Some(path) = explicit
        && path.is_file()
    {
        return Some(path.to_path_buf());
    }

    // 2. Executable directory: engines/ then root.
    if let Some(dir) = exe_dir {
        if let Some(found) = find_stockfish_in_dir(&dir.join("engines")) {
            return Some(found);
        }
        if let Some(found) = find_stockfish_in_dir(dir) {
            return Some(found);
        }
    }

    // 3. Workspace / current directory.
    if let Some(dir) = cwd {
        for sub in ["engines", "third_party", "stockfish"] {
            if let Some(found) = find_stockfish_in_dir(&dir.join(sub)) {
                return Some(found);
            }
        }
    }

    // 4. Common Windows install locations (Program Files, LocalAppData, Scoop/Chocolatey/WinGet).
    for dir in system_dirs {
        if let Some(found) = find_stockfish_in_dir(dir) {
            return Some(found);
        }
    }

    // 5. PATH fallback.
    if let Some(raw_path) = path_var {
        for dir in std::env::split_paths(raw_path) {
            if let Some(found) = find_stockfish_in_dir(&dir) {
                return Some(found);
            }
        }
    }

    None
}

fn common_windows_stockfish_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(env_key) {
            let base = PathBuf::from(base);
            dirs.push(base.join("Stockfish"));
            dirs.push(base.join("stockfish"));
        }
    }
    if let Some(local) = std::env::var_os("LocalAppData") {
        let local = PathBuf::from(local);
        dirs.push(local.join("Stockfish"));
        dirs.push(local.join("stockfish"));
        dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
        let winget_pkgs = local.join("Microsoft").join("WinGet").join("Packages");
        if let Ok(entries) = std::fs::read_dir(winget_pkgs) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with("stockfish") && entry.path().is_dir() {
                    dirs.push(entry.path());
                }
            }
        }
    }
    if let Some(scoop) = std::env::var_os("SCOOP") {
        dirs.push(PathBuf::from(scoop).join("shims"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("scoop").join("shims"));
    }
    if let Some(choco) = std::env::var_os("ChocolateyInstall") {
        dirs.push(PathBuf::from(choco).join("bin"));
    }
    dirs.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin"));
    dirs
}

fn find_stockfish_in_dir(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut candidates: Vec<(bool, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if is_stockfish_binary_name(&lower) {
            let exact = lower == "stockfish.exe" || lower == "stockfish";
            candidates.push((!exact, lower, path));
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().next().map(|(_, _, path)| path)
}

fn is_stockfish_binary_name(lower: &str) -> bool {
    lower == "stockfish"
        || lower == "stockfish.exe"
        || (lower.starts_with("stockfish") && lower.ends_with(".exe"))
}

fn engine_config_from_env() -> EngineConfig {
    match explicit_engine_path_env() {
        Some(path) => EngineConfig::new(path),
        None => EngineConfig::default(),
    }
}

fn load_settings_or_default(path: &Path) -> AppSettings {
    match load_or_default_settings(path) {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "failed to load settings; falling back to defaults"
            );
            AppSettings::default()
        }
    }
}

fn sync_engine_config(config: &mut EngineConfig, settings: &AppSettings) {
    let difficulty = match DifficultyProfile::parse(&settings.engine_difficulty) {
        Ok(profile) => profile,
        Err(error) => {
            tracing::warn!(%error, "invalid difficulty in settings; falling back to medium");
            DifficultyProfile::default()
        }
    };
    let move_time_ms = settings
        .engine_move_time_ms
        .clamp(MIN_MOVE_TIME_MS, MAX_MOVE_TIME_MS);
    config.difficulty = difficulty;
    config.move_time_ms = move_time_ms;
    config.search_timeout =
        Duration::from_millis(move_time_ms.saturating_add(SEARCH_TIMEOUT_MARGIN_MS))
            .max(DEFAULT_SEARCH_TIMEOUT);
}

fn check_square(game: &Game, status: GameStatus) -> Option<Square> {
    if matches!(status, GameStatus::Check | GameStatus::Checkmate) {
        game.position().board().king_of(game.turn())
    } else {
        None
    }
}

fn show_clock_row(ui: &mut Ui, color: Color, remaining: Duration, active: bool) {
    let label = match color {
        Color::White => "Белые",
        Color::Black => "Чёрные",
    };
    let time_text = format_clock(remaining);
    let mut rich = RichText::new(time_text).monospace().size(18.0);
    if active {
        rich = rich.strong();
    } else {
        rich = rich.weak();
    }
    if remaining <= LOW_TIME_THRESHOLD {
        rich = rich.color(ui.visuals().error_fg_color);
    }
    ui.horizontal(|ui| {
        ui.label(if active {
            RichText::new(label).strong()
        } else {
            RichText::new(label).weak()
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(rich);
        });
    });
}

fn format_clock(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let minutes = total_secs / 60;
    let seconds = total_secs % 60;
    format!("{minutes:02}:{seconds:02}")
}

fn format_eval_score(score: Score) -> String {
    match score {
        Score::Centipawns { value, .. } => format!("{:+.2}", f64::from(value) / 100.0),
        Score::Mate { moves, .. } => format!("мат {moves:+}"),
    }
}

fn import_pgn_game(text: &str) -> Result<Game, String> {
    let parsed = parse_pgn(text).map_err(|error| format!("Некорректный PGN: {error}"))?;
    parsed
        .to_game()
        .map_err(|error| format!("Ошибка воспроизведения PGN: {error}"))
}

fn resolve_engine_color(choice: SideChoice) -> Color {
    match choice {
        SideChoice::White => Color::Black,
        SideChoice::Black => Color::White,
        SideChoice::Random => {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos();
            if nanos.is_multiple_of(2) {
                Color::Black
            } else {
                Color::White
            }
        }
    }
}

fn game_result(game: &Game, end_reason: Option<EndReason>) -> GameResult {
    match end_reason {
        Some(EndReason::Timeout(Color::White) | EndReason::Resigned(Color::White)) => {
            return GameResult::BlackWin;
        }
        Some(EndReason::Timeout(Color::Black) | EndReason::Resigned(Color::Black)) => {
            return GameResult::WhiteWin;
        }
        Some(EndReason::DrawAgreed) => return GameResult::Draw,
        None => {}
    }
    match game.status() {
        GameStatus::Checkmate => match game.turn() {
            Color::White => GameResult::BlackWin,
            Color::Black => GameResult::WhiteWin,
        },
        GameStatus::Stalemate | GameStatus::Draw => GameResult::Draw,
        GameStatus::InProgress | GameStatus::Check => GameResult::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_result_maps_status_and_side_to_move() {
        let mut game = Game::new();
        assert_eq!(game_result(&game, None), GameResult::Unknown);
        assert_eq!(
            game_result(&game, Some(EndReason::Timeout(Color::White))),
            GameResult::BlackWin
        );
        assert_eq!(
            game_result(&game, Some(EndReason::Resigned(Color::Black))),
            GameResult::WhiteWin
        );
        assert_eq!(
            game_result(&game, Some(EndReason::DrawAgreed)),
            GameResult::Draw
        );

        // Fool's mate: 1. f3 e5 2. g4 Qh4#.
        for uci in ["f2f3", "e7e5", "g2g4", "d8h4"] {
            game.play_uci(uci).expect("legal move");
        }
        assert_eq!(game.status(), GameStatus::Checkmate);
        assert_eq!(game.turn(), Color::White);
        assert_eq!(game_result(&game, None), GameResult::BlackWin);
    }

    #[test]
    fn game_clock_ticks_increments_and_formats() {
        let start = Instant::now();
        let mut clock = GameClock::new(TimeControl::Blitz);
        clock.reset_tick(start);
        assert_eq!(format_clock(clock.remaining(Color::White)), "03:00");
        assert_eq!(
            clock.tick(Color::White, start + Duration::from_secs(6)),
            None
        );
        assert_eq!(format_clock(clock.remaining(Color::White)), "02:54");
        clock.on_move_played(Color::White);
        assert_eq!(format_clock(clock.remaining(Color::White)), "02:56");
        assert_eq!(format_clock(clock.remaining(Color::Black)), "03:00");
        assert_eq!(
            clock.tick(Color::White, start + Duration::from_secs(200)),
            Some(Color::White)
        );
        assert_eq!(format_clock(clock.remaining(Color::White)), "00:00");
    }

    #[test]
    fn time_control_presets_match_expected_durations() {
        assert_eq!(
            TimeControl::Bullet.initial_duration(),
            Duration::from_secs(60)
        );
        assert_eq!(TimeControl::Bullet.increment(), Duration::ZERO);
        assert_eq!(
            TimeControl::Blitz.initial_duration(),
            Duration::from_secs(180)
        );
        assert_eq!(TimeControl::Blitz.increment(), Duration::from_secs(2));
        assert_eq!(
            TimeControl::Rapid.initial_duration(),
            Duration::from_secs(600)
        );
        assert_eq!(
            TimeControl::Classical.initial_duration(),
            Duration::from_secs(1800)
        );
        let custom = TimeControl::Custom {
            minutes: 5,
            increment_secs: 3,
        };
        assert_eq!(custom.initial_duration(), Duration::from_secs(300));
        assert_eq!(custom.increment(), Duration::from_secs(3));
    }

    #[test]
    fn format_eval_score_distinguishes_cp_and_mate() {
        assert_eq!(
            format_eval_score(Score::Centipawns {
                value: 35,
                bound: None
            }),
            "+0.35"
        );
        assert_eq!(
            format_eval_score(Score::Centipawns {
                value: -120,
                bound: None
            }),
            "-1.20"
        );
        assert_eq!(
            format_eval_score(Score::Mate {
                moves: 3,
                bound: None
            }),
            "мат +3"
        );
        assert_eq!(
            format_eval_score(Score::Mate {
                moves: -2,
                bound: None
            }),
            "мат -2"
        );
    }

    #[test]
    fn import_pgn_game_replays_valid_and_rejects_invalid() {
        let game = import_pgn_game("1. e4 e5 2. Nf3 Nc6 *").expect("valid PGN");
        assert_eq!(game.history().len(), 4);
        assert!(import_pgn_game("1. e5 *").is_err());
    }

    #[test]
    fn check_square_is_king_square_only_in_check() {
        let game = Game::new();
        assert_eq!(check_square(&game, GameStatus::InProgress), None);

        // 1. e4 e5 2. Bc4 Nc6 3. Qh5 Nf6?? 4. Qxf7# is mate; use a simple check:
        // 1. e4 e5 2. Qh5 Nc6 3. Qxe5+ (black king is in check).
        let mut game = Game::new();
        for uci in ["e2e4", "e7e5", "d1h5", "b8c6", "h5e5"] {
            game.play_uci(uci).expect("legal move");
        }
        let status = game.status();
        assert_eq!(status, GameStatus::Check);
        let king = Square::from_ascii(b"e8").expect("square");
        assert_eq!(check_square(&game, status), Some(king));
    }

    #[test]
    fn engine_config_uses_default_when_env_is_missing() {
        // The helper must only read the env var; when it is not set, the
        // default binary name is used (no process is spawned here).
        if std::env::var_os(ENGINE_PATH_ENV).is_none() {
            assert_eq!(
                engine_config_from_env().binary_path,
                EngineConfig::default().binary_path
            );
        }
    }

    #[test]
    fn discover_stockfish_respects_search_order() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("chess-app-discover-{stamp}"));
        let exe_dir = root.join("bin");
        let exe_engines = exe_dir.join("engines");
        let cwd = root.join("work");
        let cwd_sf = cwd.join("third_party");
        let explicit = root.join("custom-sf.exe");
        let exe_bin = exe_engines.join("stockfish-avx2.exe");
        let cwd_bin = cwd_sf.join("stockfish.exe");

        std::fs::create_dir_all(&exe_engines).expect("create exe engines");
        std::fs::create_dir_all(&cwd_sf).expect("create cwd third_party");
        std::fs::write(&explicit, b"").expect("write explicit");
        std::fs::write(&exe_bin, b"").expect("write exe bin");
        std::fs::write(&cwd_bin, b"").expect("write cwd bin");

        assert_eq!(
            discover_stockfish_in(Some(&explicit), Some(&exe_dir), Some(&cwd), &[], None),
            Some(explicit.clone())
        );
        assert_eq!(
            discover_stockfish_in(None, Some(&exe_dir), Some(&cwd), &[], None),
            Some(exe_bin)
        );
        assert_eq!(
            discover_stockfish_in(None, None, Some(&cwd), &[], None),
            Some(cwd_bin)
        );
        assert_eq!(discover_stockfish_in(None, None, None, &[], None), None);

        let _ = std::fs::remove_dir_all(&root);
    }
}
