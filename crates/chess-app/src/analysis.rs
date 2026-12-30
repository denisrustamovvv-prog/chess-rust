//! Full-game Stockfish analysis: normalized evaluation model, move
//! classification, background worker, and `egui` evaluation graph UI.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

use chess_core::{Color, Game, GameStatus};
use chess_engine::{
    CancelToken, Engine, EngineConfig, GoParams, Info, Score, SearchOutcome, SearchRequest,
};
use egui::{
    Align2, Color32, DragValue, FontId, Painter, Pos2, ProgressBar, Rect, RichText, Sense, Stroke,
    Ui, pos2, vec2,
};

/// Visual clamp for the evaluation graph, in pawns (`±10.0`).
pub const GRAPH_MAX_PAWNS: f32 = 10.0;
/// Centipawn loss threshold for an inaccuracy (`?!`).
pub const INACCURACY_CP: i32 = 50;
/// Centipawn loss threshold for a mistake (`?`).
pub const MISTAKE_CP: i32 = 100;
/// Centipawn loss threshold for a blunder (`??`).
pub const BLUNDER_CP: i32 = 200;

/// Evaluation normalized to White's perspective.
///
/// Centipawn and mate evaluations are kept in separate fields so they are
/// never mixed:
/// - `white_cp`: positive favours White, negative favours Black.
/// - `mate_in_white`: positive means White delivers mate in `N` moves,
///   negative means Black delivers mate in `|N|` moves.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct NormalizedEval {
    pub white_cp: Option<i32>,
    pub mate_in_white: Option<i32>,
}

impl NormalizedEval {
    /// Converts a UCI score (relative to `side_to_move`) into White's perspective.
    pub fn from_uci_score(score: Score, side_to_move: Color) -> Self {
        let sign = match side_to_move {
            Color::White => 1,
            Color::Black => -1,
        };
        match score {
            Score::Centipawns { value, .. } => Self {
                white_cp: Some(value.saturating_mul(sign)),
                mate_in_white: None,
            },
            Score::Mate { moves, .. } => Self {
                white_cp: None,
                mate_in_white: Some(moves.saturating_mul(sign)),
            },
        }
    }

    /// Formats the evaluation for text display (`+0.35`, `-1.20`, `#3`, `#-2`).
    pub fn format_text(self) -> String {
        if let Some(mate) = self.mate_in_white {
            format!("#{mate}")
        } else if let Some(cp) = self.white_cp {
            format!("{:+.2}", f64::from(cp) / 100.0)
        } else {
            "—".to_owned()
        }
    }

    /// Maps the evaluation to a bounded pawn value for the graph (`±GRAPH_MAX_PAWNS`).
    pub fn graph_value_pawns(self, checkmated: Option<Color>) -> Option<f32> {
        if let Some(loser) = checkmated {
            return Some(match loser {
                Color::White => -GRAPH_MAX_PAWNS,
                Color::Black => GRAPH_MAX_PAWNS,
            });
        }
        if let Some(mate) = self.mate_in_white {
            return Some(if mate > 0 {
                GRAPH_MAX_PAWNS
            } else if mate < 0 {
                -GRAPH_MAX_PAWNS
            } else {
                0.0
            });
        }
        self.white_cp
            .map(|cp| (cp as f32 / 100.0).clamp(-GRAPH_MAX_PAWNS, GRAPH_MAX_PAWNS))
    }

    /// Mate distance relative to `side` (positive: `side` mates; negative: `side` gets mated).
    fn mate_for_side(self, side: Color) -> Option<i32> {
        self.mate_in_white.map(|m| match side {
            Color::White => m,
            Color::Black => m.saturating_neg(),
        })
    }

    /// Centipawn score relative to `side` (only when `white_cp` is present).
    fn cp_for_side(self, side: Color) -> Option<i32> {
        self.white_cp.map(|cp| match side {
            Color::White => cp,
            Color::Black => cp.saturating_neg(),
        })
    }
}

/// Quality classification of a played move relative to the side that moved.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MoveClass {
    #[default]
    Clean,
    Inaccuracy,
    Mistake,
    Blunder,
}

impl MoveClass {
    /// Short annotation symbol shown in the move list.
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Clean => "",
            Self::Inaccuracy => "?!",
            Self::Mistake => "?",
            Self::Blunder => "??",
        }
    }

    /// Human-readable Russian label for tooltips and summaries.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clean => "",
            Self::Inaccuracy => "Неточность",
            Self::Mistake => "Ошибка",
            Self::Blunder => "Зевок",
        }
    }
}

/// Classifies a move played by `mover` given normalized evaluations before and after the move.
pub fn classify_move(
    before: NormalizedEval,
    after: NormalizedEval,
    mover: Color,
    after_checkmated: Option<Color>,
) -> MoveClass {
    // If the move itself delivered checkmate, it is always clean.
    if after_checkmated == Some(mover.other()) {
        return MoveClass::Clean;
    }

    let before_mate = before.mate_for_side(mover);
    let after_mate = if after_checkmated == Some(mover) {
        Some(-1)
    } else {
        after.mate_for_side(mover)
    };

    match (before_mate, after_mate) {
        // Walked into forced mate when not already getting mated.
        (None | Some(0..), Some(m)) if m < 0 => MoveClass::Blunder,
        // Already getting mated before and still getting mated: not classified further.
        (Some(b), Some(a)) if b < 0 && a < 0 => MoveClass::Clean,
        // Escaped forced mate!
        (Some(b), _) if b < 0 => MoveClass::Clean,
        // Had a forced winning mate and gave it up.
        (Some(1..), None) => {
            let after_cp = after.cp_for_side(mover).unwrap_or(0);
            if after_cp < 200 {
                MoveClass::Blunder
            } else if after_cp < 500 {
                MoveClass::Mistake
            } else {
                MoveClass::Inaccuracy
            }
        }
        // Still has a forced winning mate (even if slightly slower): treat as clean unless lost.
        (Some(1..), Some(1..)) => MoveClass::Clean,
        // Standard centipawn comparison.
        _ => {
            let (Some(b), Some(a)) = (before.cp_for_side(mover), after.cp_for_side(mover)) else {
                return MoveClass::Clean;
            };
            let loss = (b - a).max(0);
            if loss >= BLUNDER_CP {
                MoveClass::Blunder
            } else if loss >= MISTAKE_CP {
                MoveClass::Mistake
            } else if loss >= INACCURACY_CP {
                MoveClass::Inaccuracy
            } else {
                MoveClass::Clean
            }
        }
    }
}

/// One principal variation line reported by the engine for a position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PvLine {
    /// 1-based `MultiPV` rank.
    pub rank: u32,
    /// Evaluation normalized to White's perspective.
    pub eval: NormalizedEval,
    /// Depth reported on this `info` line, if any.
    pub depth: Option<u32>,
    /// Sequence of UCI moves in the principal variation.
    pub pv_uci: Vec<String>,
}

/// Analysis result for a single ply (`0..=N`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PositionAnalysis {
    pub ply: usize,
    pub fen: String,
    pub side_to_move: Color,
    pub eval: NormalizedEval,
    pub checkmated: Option<Color>,
    pub best_move: Option<String>,
    pub lines: Vec<PvLine>,
}

impl PositionAnalysis {
    /// Formats the headline evaluation, displaying `#N` / `#-N` for mates
    /// and checkmated positions.
    pub fn display_eval(&self) -> String {
        if let Some(loser) = self.checkmated {
            return match loser {
                Color::White => "0–1 (мат)".to_owned(),
                Color::Black => "1–0 (мат)".to_owned(),
            };
        }
        self.eval.format_text()
    }

    /// Bounded graph value in `[-GRAPH_MAX_PAWNS, +GRAPH_MAX_PAWNS]`.
    pub fn graph_value(&self) -> Option<f32> {
        self.eval.graph_value_pawns(self.checkmated)
    }
}

/// Extracts the latest `MultiPV` lines from collected UCI `info` responses.
pub fn extract_multipv_lines(infos: &[Info], side_to_move: Color) -> Vec<PvLine> {
    let mut by_rank: BTreeMap<u32, PvLine> = BTreeMap::new();
    for info in infos {
        if info.score.is_none() && info.pv.is_empty() {
            continue;
        }
        let rank = info.multipv.unwrap_or(1);
        let eval = info
            .score
            .map(|score| NormalizedEval::from_uci_score(score, side_to_move))
            .unwrap_or_default();
        let replace = by_rank
            .get(&rank)
            .is_none_or(|prev| info.depth.unwrap_or(0) >= prev.depth.unwrap_or(0));
        if replace {
            by_rank.insert(
                rank,
                PvLine {
                    rank,
                    eval,
                    depth: info.depth,
                    pv_uci: info.pv.clone(),
                },
            );
        }
    }
    by_rank.into_values().collect()
}

/// Search limit mode for per-ply game analysis.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AnalysisLimitMode {
    Depth,
    MoveTimeMs,
}

/// User-configurable parameters for a full-game analysis run.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AnalysisSettings {
    pub mode: AnalysisLimitMode,
    pub depth: u32,
    pub move_time_ms: u64,
    pub multipv: u32,
}

impl Default for AnalysisSettings {
    fn default() -> Self {
        Self {
            mode: AnalysisLimitMode::Depth,
            depth: 10,
            move_time_ms: 200,
            multipv: 3,
        }
    }
}

impl AnalysisSettings {
    pub fn to_go_params(self) -> GoParams {
        match self.mode {
            AnalysisLimitMode::Depth => GoParams::depth(self.depth.clamp(1, 30)),
            AnalysisLimitMode::MoveTimeMs => GoParams::movetime(self.move_time_ms.clamp(50, 5_000)),
        }
    }
}

/// Snapshot of one ply (`0..=N`) queued for background analysis.
#[derive(Clone, Debug)]
pub struct SnapshotEntry {
    pub ply: usize,
    pub fen: String,
    pub side_to_move: Color,
    pub request: SearchRequest,
    pub terminal_status: Option<GameStatus>,
}

/// Builds an ordered snapshot of all positions in `game` (`0..=history.len()`).
pub fn snapshot_game(game: &Game, settings: AnalysisSettings) -> Vec<SnapshotEntry> {
    let limits = settings.to_go_params();
    let mut replay = Game::from_position(game.initial_position().clone());
    let mut entries = Vec::with_capacity(game.history().len() + 1);

    let push_entry = |entries: &mut Vec<SnapshotEntry>, ply: usize, state: &Game| {
        let status = state.status();
        let terminal_status = status.is_over().then_some(status);
        entries.push(SnapshotEntry {
            ply,
            fen: state.position().to_fen(),
            side_to_move: state.turn(),
            request: SearchRequest::from_game(state, limits.clone()),
            terminal_status,
        });
    };

    push_entry(&mut entries, 0, &replay);
    for (index, entry) in game.history().iter().enumerate() {
        if replay.play(entry.chess_move()).is_err() {
            break;
        }
        push_entry(&mut entries, index + 1, &replay);
    }
    entries
}

/// Messages sent from the background analysis thread to the GUI thread.
#[derive(Debug)]
pub enum AnalysisEvent {
    Started {
        generation: u64,
        total: usize,
    },
    Progress {
        generation: u64,
        analyzed: usize,
        total: usize,
        entry: PositionAnalysis,
    },
    Finished {
        generation: u64,
    },
    Cancelled {
        generation: u64,
    },
    Failed {
        generation: u64,
        message: String,
    },
}

/// Background worker running full-game analysis off the GUI thread.
pub struct AnalysisWorker {
    events: Receiver<AnalysisEvent>,
    cancel: CancelToken,
    handle: Option<JoinHandle<()>>,
}

impl AnalysisWorker {
    /// Spawns a background thread to analyze `snapshot` with a dedicated engine process.
    pub fn spawn(
        generation: u64,
        config: EngineConfig,
        multipv: u32,
        snapshot: Vec<SnapshotEntry>,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        let engine_config = config.with_multipv(multipv.clamp(1, 5));

        let handle = thread::Builder::new()
            .name("chess-analysis-worker".to_owned())
            .spawn(move || analysis_main(generation, engine_config, snapshot, tx, worker_cancel))?;

        Ok(Self {
            events: rx,
            cancel,
            handle: Some(handle),
        })
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn poll_events(&self) -> Vec<AnalysisEvent> {
        self.events.try_iter().collect()
    }
}

impl Drop for AnalysisWorker {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn analysis_main(
    generation: u64,
    config: EngineConfig,
    snapshot: Vec<SnapshotEntry>,
    events: mpsc::Sender<AnalysisEvent>,
    cancel: CancelToken,
) {
    let total = snapshot.len();
    if events
        .send(AnalysisEvent::Started { generation, total })
        .is_err()
    {
        return;
    }

    let mut engine = match Engine::start(config) {
        Ok(engine) => engine,
        Err(error) => {
            tracing::warn!(%error, "analysis engine failed to start");
            let _ = events.send(AnalysisEvent::Failed {
                generation,
                message: format!("Не удалось запустить Stockfish для анализа: {error}"),
            });
            return;
        }
    };

    for (index, item) in snapshot.into_iter().enumerate() {
        if cancel.is_cancelled() {
            let _ = events.send(AnalysisEvent::Cancelled { generation });
            let _ = engine.quit();
            return;
        }

        let entry = if let Some(status) = item.terminal_status {
            let checkmated = (status == GameStatus::Checkmate).then_some(item.side_to_move);
            let eval = if status == GameStatus::Checkmate {
                NormalizedEval::default()
            } else {
                NormalizedEval {
                    white_cp: Some(0),
                    mate_in_white: None,
                }
            };
            PositionAnalysis {
                ply: item.ply,
                fen: item.fen,
                side_to_move: item.side_to_move,
                eval,
                checkmated,
                best_move: None,
                lines: Vec::new(),
            }
        } else {
            match engine.search(&item.request, &cancel) {
                Ok(result) if result.outcome == SearchOutcome::Cancelled => {
                    let _ = events.send(AnalysisEvent::Cancelled { generation });
                    let _ = engine.quit();
                    return;
                }
                Ok(result) => {
                    let lines = extract_multipv_lines(&result.info, item.side_to_move);
                    let eval = lines.first().map(|line| line.eval).unwrap_or_default();
                    PositionAnalysis {
                        ply: item.ply,
                        fen: item.fen,
                        side_to_move: item.side_to_move,
                        eval,
                        checkmated: None,
                        best_move: result.best_move,
                        lines,
                    }
                }
                Err(error) => {
                    if cancel.is_cancelled() {
                        let _ = events.send(AnalysisEvent::Cancelled { generation });
                    } else {
                        tracing::warn!(%error, ply = item.ply, "analysis search failed");
                        let _ = events.send(AnalysisEvent::Failed {
                            generation,
                            message: format!("Ошибка анализа (полуход {}): {error}", item.ply),
                        });
                    }
                    let _ = engine.quit();
                    return;
                }
            }
        };

        if events
            .send(AnalysisEvent::Progress {
                generation,
                analyzed: index + 1,
                total,
                entry,
            })
            .is_err()
        {
            let _ = engine.quit();
            return;
        }
    }

    let _ = events.send(AnalysisEvent::Finished { generation });
    let _ = engine.quit();
}

/// GUI-owned state for game analysis.
#[derive(Default)]
pub struct AnalysisState {
    pub open: bool,
    pub settings: AnalysisSettings,
    pub running: bool,
    pub generation: u64,
    pub expected_fens: Vec<String>,
    pub positions: Vec<Option<PositionAnalysis>>,
    /// Classification of the move leading to ply `i` (`move_classes[0]` is always `Clean`).
    pub move_classes: Vec<MoveClass>,
    pub analyzed: usize,
    pub total: usize,
    pub selected_ply: Option<usize>,
    pub error: Option<String>,
    worker: Option<AnalysisWorker>,
}

impl AnalysisState {
    /// Cancels any active analysis and clears stale results.
    pub fn cancel_and_reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(worker) = self.worker.take() {
            worker.cancel();
        }
        self.running = false;
        self.expected_fens.clear();
        self.positions.clear();
        self.move_classes.clear();
        self.analyzed = 0;
        self.total = 0;
        self.selected_ply = None;
        self.error = None;
    }

    /// Stops a running analysis while keeping results collected so far.
    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(worker) = self.worker.take() {
            worker.cancel();
        }
        self.running = false;
    }

    /// Starts full-game analysis on a background thread.
    pub fn start(&mut self, game: &Game, config: EngineConfig) {
        self.cancel_and_reset();
        let snapshot = snapshot_game(game, self.settings);
        let total = snapshot.len();
        let expected_fens: Vec<String> = snapshot.iter().map(|s| s.fen.clone()).collect();
        let generation = self.generation;

        match AnalysisWorker::spawn(generation, config, self.settings.multipv, snapshot) {
            Ok(worker) => {
                self.expected_fens = expected_fens;
                self.positions = vec![None; total];
                self.move_classes = vec![MoveClass::Clean; total];
                self.analyzed = 0;
                self.total = total;
                self.selected_ply = Some(game.history().len());
                self.running = true;
                self.worker = Some(worker);
            }
            Err(error) => {
                self.error = Some(format!("Не удалось запустить поток анализа: {error}"));
            }
        }
    }

    /// Polls events from the background worker and drops stale results.
    pub fn poll(&mut self) {
        let Some(worker) = self.worker.as_ref() else {
            return;
        };
        let events = worker.poll_events();
        let mut finished = false;
        for event in events {
            match event {
                AnalysisEvent::Started { generation, total } => {
                    if generation == self.generation {
                        self.total = total;
                        self.running = true;
                    }
                }
                AnalysisEvent::Progress {
                    generation,
                    analyzed,
                    total,
                    entry,
                } => {
                    if self.accept_progress(generation, entry) {
                        self.analyzed = analyzed;
                        self.total = total;
                    }
                }
                AnalysisEvent::Finished { generation } => {
                    if generation == self.generation {
                        self.running = false;
                        finished = true;
                    }
                }
                AnalysisEvent::Cancelled { generation } => {
                    if generation == self.generation {
                        self.running = false;
                        finished = true;
                    }
                }
                AnalysisEvent::Failed {
                    generation,
                    message,
                } => {
                    if generation == self.generation {
                        self.running = false;
                        self.error = Some(message);
                        finished = true;
                    }
                }
            }
        }
        if finished {
            self.worker = None;
        }
    }

    /// Validates `generation` and target FEN before storing a position analysis.
    pub fn accept_progress(&mut self, generation: u64, entry: PositionAnalysis) -> bool {
        if generation != self.generation {
            tracing::debug!(
                generation,
                expected = self.generation,
                "ignoring stale analysis generation"
            );
            return false;
        }
        let Some(expected_fen) = self.expected_fens.get(entry.ply) else {
            tracing::debug!(ply = entry.ply, "ignoring out-of-range analysis ply");
            return false;
        };
        if expected_fen != &entry.fen {
            tracing::debug!(ply = entry.ply, "ignoring analysis for mismatched FEN");
            return false;
        }
        let ply = entry.ply;
        if let Some(slot) = self.positions.get_mut(ply) {
            *slot = Some(entry);
        }
        self.recompute_class(ply);
        self.recompute_class(ply + 1);
        true
    }

    fn recompute_class(&mut self, ply: usize) {
        if ply == 0 || ply >= self.positions.len() {
            return;
        }
        if let (Some(before), Some(after)) = (&self.positions[ply - 1], &self.positions[ply]) {
            self.move_classes[ply] =
                classify_move(before.eval, after.eval, before.side_to_move, after.checkmated);
        }
    }

    /// Optional move annotation slice (`index = ply`, `1..=N`).
    pub fn annotations(&self) -> Option<&[MoveClass]> {
        (!self.move_classes.is_empty()).then_some(self.move_classes.as_slice())
    }
}

/// Actions emitted by the analysis panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalysisAction {
    None,
    Start,
    Stop,
    Close,
    SelectPly(usize),
}

/// Renders the analysis controls, clickable `egui::Painter` evaluation graph,
/// and `MultiPV` lines for the selected ply.
pub fn show_panel(ui: &mut Ui, state: &mut AnalysisState, total_plies: usize) -> AnalysisAction {
    let mut action = AnalysisAction::None;

    ui.horizontal(|ui| {
        ui.strong("Анализ партии");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Закрыть").clicked() {
                action = AnalysisAction::Close;
            }
        });
    });

    ui.horizontal_wrapped(|ui| {
        ui.radio_value(
            &mut state.settings.mode,
            AnalysisLimitMode::Depth,
            "Глубина",
        );
        ui.add_enabled(
            state.settings.mode == AnalysisLimitMode::Depth,
            DragValue::new(&mut state.settings.depth).range(1..=24),
        );
        ui.radio_value(
            &mut state.settings.mode,
            AnalysisLimitMode::MoveTimeMs,
            "Время (мс)",
        );
        ui.add_enabled(
            state.settings.mode == AnalysisLimitMode::MoveTimeMs,
            DragValue::new(&mut state.settings.move_time_ms)
                .range(50..=5_000)
                .speed(25.0),
        );
        ui.label("MultiPV:");
        ui.add(DragValue::new(&mut state.settings.multipv).range(1..=3));

        if state.running {
            if ui.button("Остановить").clicked() {
                action = AnalysisAction::Stop;
            }
        } else if ui.button("Анализировать партию").clicked() {
            action = AnalysisAction::Start;
        }
    });

    if state.running && state.total > 0 {
        let fraction = state.analyzed as f32 / state.total as f32;
        ui.add(
            ProgressBar::new(fraction)
                .text(format!("Проанализировано: {} / {}", state.analyzed, state.total)),
        );
    } else if state.total > 0 && state.analyzed > 0 {
        ui.weak(format!(
            "Проанализировано: {} / {}",
            state.analyzed, state.total
        ));
    }

    if let Some(error) = &state.error {
        ui.colored_label(ui.visuals().error_fg_color, RichText::new(error).small());
    }

    ui.add_space(4.0);
    if let Some(clicked_ply) = show_eval_graph(ui, state, total_plies) {
        action = AnalysisAction::SelectPly(clicked_ply);
    }

    if let Some(ply) = state.selected_ply {
        ui.add_space(4.0);
        if let Some(Some(pos)) = state.positions.get(ply) {
            let class_note = state
                .move_classes
                .get(ply)
                .copied()
                .filter(|c| *c != MoveClass::Clean)
                .map(|c| format!(" · {} ({})", c.symbol(), c.label()))
                .unwrap_or_default();
            ui.label(
                RichText::new(format!(
                    "Полуход {ply}: {}{class_note}",
                    pos.display_eval()
                ))
                .strong(),
            );
            if pos.lines.is_empty() {
                if let Some(best) = &pos.best_move {
                    ui.weak(format!("Лучший ход: {best}"));
                }
            } else {
                for line in &pos.lines {
                    let pv_preview: String = line
                        .pv_uci
                        .iter()
                        .take(6)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let depth_text = line
                        .depth
                        .map(|d| format!("d{d} "))
                        .unwrap_or_default();
                    ui.monospace(
                        RichText::new(format!(
                            "{}. {} {depth_text}{pv_preview}",
                            line.rank,
                            line.eval.format_text()
                        ))
                        .small(),
                    );
                }
            }
        } else {
            ui.weak(format!("Полуход {ply}: ещё не проанализирован."));
        }
    }

    action
}

fn show_eval_graph(ui: &mut Ui, state: &AnalysisState, total_plies: usize) -> Option<usize> {
    let desired = vec2(ui.available_width().max(180.0), 110.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 4.0, Color32::from_rgb(38, 40, 44));
    let mid_y = rect.center().y;
    let half_h = (rect.height() * 0.44).max(10.0);

    // Zero baseline.
    painter.line_segment(
        [pos2(rect.left(), mid_y), pos2(rect.right(), mid_y)],
        Stroke::new(1.0, Color32::from_gray(120)),
    );

    // Scale labels.
    let font = FontId::proportional(10.0);
    painter.text(
        rect.left_top() + vec2(4.0, 2.0),
        Align2::LEFT_TOP,
        "+10",
        font.clone(),
        Color32::from_gray(180),
    );
    painter.text(
        rect.left_bottom() + vec2(4.0, -2.0),
        Align2::LEFT_BOTTOM,
        "-10",
        font,
        Color32::from_gray(180),
    );

    let count = state.positions.len().max(total_plies + 1);
    if count <= 1 {
        return None;
    }
    let x_for_ply = |ply: usize| -> f32 {
        rect.left() + (ply as f32 / (count - 1) as f32) * rect.width()
    };
    let y_for_pawns = |pawns: f32| -> f32 {
        mid_y - (pawns / GRAPH_MAX_PAWNS).clamp(-1.0, 1.0) * half_h
    };

    paint_eval_series(&painter, rect, mid_y, &state.positions, x_for_ply, y_for_pawns);

    if let Some(selected) = state.selected_ply {
        let sx = x_for_ply(selected.min(count - 1));
        painter.line_segment(
            [pos2(sx, rect.top()), pos2(sx, rect.bottom())],
            Stroke::new(1.5, Color32::from_rgb(245, 194, 66)),
        );
    }

    if response.clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let ratio = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let ply = (ratio * (count - 1) as f32).round() as usize;
        return Some(ply.min(count - 1));
    }

    None
}

fn paint_eval_series<FX, FY>(
    painter: &Painter,
    rect: Rect,
    mid_y: f32,
    positions: &[Option<PositionAnalysis>],
    x_for_ply: FX,
    y_for_pawns: FY,
) where
    FX: Fn(usize) -> f32,
    FY: Fn(f32) -> f32,
{
    let mut prev: Option<Pos2> = None;
    for (ply, slot) in positions.iter().enumerate() {
        let Some(pawns) = slot.as_ref().and_then(PositionAnalysis::graph_value) else {
            prev = None;
            continue;
        };
        let point = pos2(x_for_ply(ply), y_for_pawns(pawns));
        // Simple vertical advantage fill bar.
        let fill_color = if pawns >= 0.0 {
            Color32::from_rgba_unmultiplied(235, 235, 235, 70)
        } else {
            Color32::from_rgba_unmultiplied(15, 15, 20, 120)
        };
        let top = point.y.min(mid_y).clamp(rect.top(), rect.bottom());
        let bottom = point.y.max(mid_y).clamp(rect.top(), rect.bottom());
        let bar_half = (rect.width() / positions.len().max(1) as f32 * 0.5).clamp(1.0, 6.0);
        painter.rect_filled(
            Rect::from_min_max(pos2(point.x - bar_half, top), pos2(point.x + bar_half, bottom)),
            0.0,
            fill_color,
        );
        if let Some(prev_pt) = prev {
            painter.line_segment(
                [prev_pt, point],
                Stroke::new(2.0, Color32::from_rgb(120, 200, 255)),
            );
        }
        prev = Some(point);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chess_engine::ScoreBound;

    #[test]
    fn normalizes_cp_and_mate_scores_to_white_perspective() {
        let white_cp = NormalizedEval::from_uci_score(
            Score::Centipawns {
                value: 120,
                bound: None,
            },
            Color::White,
        );
        assert_eq!(white_cp.white_cp, Some(120));
        assert_eq!(white_cp.mate_in_white, None);
        assert_eq!(white_cp.format_text(), "+1.20");

        let black_cp = NormalizedEval::from_uci_score(
            Score::Centipawns {
                value: 120,
                bound: None,
            },
            Color::Black,
        );
        assert_eq!(black_cp.white_cp, Some(-120));
        assert_eq!(black_cp.mate_in_white, None);
        assert_eq!(black_cp.format_text(), "-1.20");

        let white_mate = NormalizedEval::from_uci_score(
            Score::Mate {
                moves: 3,
                bound: Some(ScoreBound::Lower),
            },
            Color::White,
        );
        assert_eq!(white_mate.white_cp, None);
        assert_eq!(white_mate.mate_in_white, Some(3));
        assert_eq!(white_mate.format_text(), "#3");
        assert_eq!(white_mate.graph_value_pawns(None), Some(GRAPH_MAX_PAWNS));

        let black_mate = NormalizedEval::from_uci_score(
            Score::Mate {
                moves: 2,
                bound: None,
            },
            Color::Black,
        );
        assert_eq!(black_mate.white_cp, None);
        assert_eq!(black_mate.mate_in_white, Some(-2));
        assert_eq!(black_mate.format_text(), "#-2");
        assert_eq!(black_mate.graph_value_pawns(None), Some(-GRAPH_MAX_PAWNS));
    }

    #[test]
    fn classifies_inaccuracy_mistake_blunder_and_mate_loss() {
        let cp = |v: i32| NormalizedEval {
            white_cp: Some(v),
            mate_in_white: None,
        };
        let mate = |m: i32| NormalizedEval {
            white_cp: None,
            mate_in_white: Some(m),
        };

        assert_eq!(classify_move(cp(0), cp(-30), Color::White, None), MoveClass::Clean);
        assert_eq!(
            classify_move(cp(0), cp(-60), Color::White, None),
            MoveClass::Inaccuracy
        );
        assert_eq!(
            classify_move(cp(0), cp(-120), Color::White, None),
            MoveClass::Mistake
        );
        assert_eq!(
            classify_move(cp(0), cp(-250), Color::White, None),
            MoveClass::Blunder
        );
        // Black moving: losing advantage means White's cp rises.
        assert_eq!(
            classify_move(cp(-100), cp(150), Color::Black, None),
            MoveClass::Blunder
        );
        // Dropping forced mate to equal position is a blunder.
        assert_eq!(
            classify_move(mate(3), cp(50), Color::White, None),
            MoveClass::Blunder
        );
        // Walking into forced mate is a blunder.
        assert_eq!(
            classify_move(cp(100), mate(-2), Color::White, None),
            MoveClass::Blunder
        );
        // Delivering checkmate is always clean.
        assert_eq!(
            classify_move(mate(1), NormalizedEval::default(), Color::White, Some(Color::Black)),
            MoveClass::Clean
        );
    }

    #[test]
    fn classifies_mate_guard_edge_cases() {
        let none = NormalizedEval::default();
        let mate = |m: i32| NormalizedEval {
            white_cp: None,
            mate_in_white: Some(m),
        };
        let cp = |v: i32| NormalizedEval {
            white_cp: Some(v),
            mate_in_white: None,
        };

        // (None, Some(-3)) -> walked into forced mate -> Blunder.
        assert_eq!(
            classify_move(none, mate(-3), Color::White, None),
            MoveClass::Blunder
        );
        // (Some(0), Some(-1)) -> mate-0 into getting mated -> Blunder.
        assert_eq!(
            classify_move(mate(0), mate(-1), Color::White, None),
            MoveClass::Blunder
        );
        // (Some(-5), Some(-2)) -> already getting mated and still getting mated -> Clean.
        assert_eq!(
            classify_move(mate(-5), mate(-2), Color::White, None),
            MoveClass::Clean
        );
        // (Some(-4), None) -> escaped forced mate -> Clean.
        assert_eq!(
            classify_move(mate(-4), none, Color::White, None),
            MoveClass::Clean
        );
        // (Some(-3), Some(0)) -> escaped forced mate to mate(0) -> Clean.
        assert_eq!(
            classify_move(mate(-3), mate(0), Color::White, None),
            MoveClass::Clean
        );
        // (None, Some(0)) and (Some(0), None) must NOT fall into negative-mate branches.
        assert_eq!(
            classify_move(none, mate(0), Color::White, None),
            MoveClass::Clean
        );
        assert_eq!(
            classify_move(cp(0), mate(0), Color::White, None),
            MoveClass::Clean
        );
        assert_eq!(
            classify_move(mate(0), none, Color::White, None),
            MoveClass::Clean
        );
        assert_eq!(
            classify_move(mate(0), cp(0), Color::White, None),
            MoveClass::Clean
        );
    }

    #[test]
    fn accepts_only_matching_generation_and_fen() {
        let mut state = AnalysisState {
            generation: 5,
            expected_fens: vec!["fen-0".to_owned(), "fen-1".to_owned()],
            positions: vec![None, None],
            move_classes: vec![MoveClass::Clean, MoveClass::Clean],
            ..AnalysisState::default()
        };

        let stale_gen = PositionAnalysis {
            ply: 0,
            fen: "fen-0".to_owned(),
            side_to_move: Color::White,
            eval: NormalizedEval {
                white_cp: Some(20),
                mate_in_white: None,
            },
            checkmated: None,
            best_move: None,
            lines: Vec::new(),
        };
        assert!(!state.accept_progress(4, stale_gen));
        assert!(state.positions[0].is_none());

        let wrong_fen = PositionAnalysis {
            ply: 1,
            fen: "wrong-fen".to_owned(),
            side_to_move: Color::Black,
            eval: NormalizedEval {
                white_cp: Some(30),
                mate_in_white: None,
            },
            checkmated: None,
            best_move: None,
            lines: Vec::new(),
        };
        assert!(!state.accept_progress(5, wrong_fen));
        assert!(state.positions[1].is_none());

        let valid = PositionAnalysis {
            ply: 0,
            fen: "fen-0".to_owned(),
            side_to_move: Color::White,
            eval: NormalizedEval {
                white_cp: Some(20),
                mate_in_white: None,
            },
            checkmated: None,
            best_move: Some("e2e4".to_owned()),
            lines: Vec::new(),
        };
        assert!(state.accept_progress(5, valid));
        assert!(state.positions[0].is_some());
    }

    #[test]
    fn extracts_latest_multipv_lines() {
        let infos = vec![
            Info {
                depth: Some(6),
                multipv: Some(1),
                score: Some(Score::Centipawns {
                    value: 20,
                    bound: None,
                }),
                pv: vec!["e2e4".to_owned()],
                ..Info::default()
            },
            Info {
                depth: Some(8),
                multipv: Some(1),
                score: Some(Score::Centipawns {
                    value: 45,
                    bound: None,
                }),
                pv: vec!["e2e4".to_owned(), "e7e5".to_owned()],
                ..Info::default()
            },
            Info {
                depth: Some(8),
                multipv: Some(2),
                score: Some(Score::Centipawns {
                    value: 15,
                    bound: None,
                }),
                pv: vec!["d2d4".to_owned()],
                ..Info::default()
            },
        ];
        let lines = extract_multipv_lines(&infos, Color::Black);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].rank, 1);
        assert_eq!(lines[0].eval.white_cp, Some(-45));
        assert_eq!(lines[1].rank, 2);
        assert_eq!(lines[1].eval.white_cp, Some(-15));
    }
}
