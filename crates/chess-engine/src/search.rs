//! High-level UCI engine session and search API.
//!
//! [`Engine`] owns an [`EngineProcess`], performs the `uci` / `isready`
//! handshake, applies configured options, and runs searches. A search sends
//! `position` and `go`, collects `info` lines, and returns when `bestmove`
//! arrives. Long searches can be interrupted cooperatively with a
//! [`CancelToken`] (or bounded by [`EngineConfig::search_timeout`]); the
//! controller then sends `stop` and waits for the engine's final `bestmove`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chess_core::{Game, Position};

use crate::config::{DifficultyProfile, EngineConfig};
use crate::error::{EngineError, Result};
use crate::process::{EngineProcess, ShutdownOutcome};
use crate::uci::{
    GoParams, Info, PositionSetup, UciCommand, UciOption, UciOptionKind, UciResponse,
};

/// How long to wait between checks for cancellation and deadline expiry.
const POLL_SLICE: Duration = Duration::from_millis(10);

/// Cooperative cancellation flag for a running search.
///
/// Clones share the same flag, so another thread (for example a GUI event
/// handler) can call [`CancelToken::cancel`] while [`Engine::search`] waits for
/// `bestmove`.
#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Creates a fresh, non-cancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation of the associated search.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Clears a previous cancellation so the token can be reused.
    pub fn reset(&self) {
        self.cancelled.store(false, Ordering::SeqCst);
    }

    /// Returns `true` once [`CancelToken::cancel`] has been called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Position and limits for one search request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRequest {
    /// Starting position of the game (`startpos` or a FEN string).
    pub setup: PositionSetup,
    /// Moves played from `setup` in UCI notation.
    pub moves: Vec<String>,
    /// Search limits passed to `go`.
    pub limits: GoParams,
}

impl SearchRequest {
    /// Searches from the standard initial position without history.
    pub fn startpos(limits: GoParams) -> Self {
        Self {
            setup: PositionSetup::StartPos,
            moves: Vec::new(),
            limits,
        }
    }

    /// Searches a single position by its FEN, without move history.
    pub fn from_position(position: &Position, limits: GoParams) -> Self {
        Self {
            setup: PositionSetup::Fen(position.to_fen()),
            moves: Vec::new(),
            limits,
        }
    }

    /// Searches a game, preserving its initial position and full move history
    /// so the engine can detect repetitions correctly.
    pub fn from_game(game: &Game, limits: GoParams) -> Self {
        let initial = game.initial_position();
        let setup = if initial == &Position::new() {
            PositionSetup::StartPos
        } else {
            PositionSetup::Fen(initial.to_fen())
        };
        let moves = game
            .history()
            .iter()
            .map(|entry| entry.uci().to_owned())
            .collect();

        Self {
            setup,
            moves,
            limits,
        }
    }
}

/// Why a search finished.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SearchOutcome {
    /// The engine produced `bestmove` within the limits on its own.
    Completed,
    /// The search was stopped through a [`CancelToken`].
    Cancelled,
    /// The configured search timeout expired and the search was stopped.
    TimedOut,
}

/// Result of a finished search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    /// How the search finished.
    pub outcome: SearchOutcome,
    /// Best move reported by the engine in UCI notation, if any.
    ///
    /// Callers should still validate it against the expected game position
    /// (for example with `Game::play_uci`), because the engine may have
    /// searched a different position.
    pub best_move: Option<String>,
    /// Ponder move reported by the engine, if any.
    pub ponder: Option<String>,
    /// `info` lines collected during the search, in arrival order.
    pub info: Vec<Info>,
}

impl SearchResult {
    /// Whether the search was interrupted through a [`CancelToken`].
    pub fn is_cancelled(&self) -> bool {
        self.outcome == SearchOutcome::Cancelled
    }
}

/// Information advertised by the engine during the `uci` handshake.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineInfo {
    /// `id name` value.
    pub name: Option<String>,
    /// `id author` value.
    pub author: Option<String>,
    /// Options declared with `option ...` lines.
    pub options: Vec<UciOption>,
}

impl EngineInfo {
    /// Finds a declared option by its exact UCI name.
    pub fn option(&self, name: &str) -> Option<&UciOption> {
        self.options.iter().find(|option| option.name == name)
    }
}

/// A ready-to-use UCI engine session.
pub struct Engine {
    process: EngineProcess,
    config: EngineConfig,
    info: EngineInfo,
}

impl Engine {
    /// Starts the engine binary from `config` and performs the UCI handshake.
    ///
    /// Sends `uci`, waits for `uciok`, applies `Threads`, `Hash`, and `MultiPV`
    /// with `setoption`, then waits for `readyok`.
    pub fn start(config: EngineConfig) -> Result<Self> {
        config.validate()?;
        let process = EngineProcess::spawn(&config)?;
        Self::from_process(process, config)
    }

    /// Performs the UCI handshake over an already spawned process.
    pub fn from_process(process: EngineProcess, config: EngineConfig) -> Result<Self> {
        config.validate()?;
        let mut engine = Self {
            process,
            config,
            info: EngineInfo::default(),
        };
        engine.initialize()?;
        Ok(engine)
    }

    fn initialize(&mut self) -> Result<()> {
        self.info = EngineInfo::default();
        self.process.send_command(&UciCommand::Uci)?;

        let mut info = EngineInfo::default();
        let deadline = Instant::now() + self.config.handshake_timeout;
        pump_until(
            &mut self.process,
            deadline,
            "waiting for 'uciok'",
            |line| -> Result<bool> {
                match UciResponse::parse(line) {
                    Ok(UciResponse::UciOk) => return Ok(true),
                    Ok(UciResponse::IdName(name)) => info.name = Some(name),
                    Ok(UciResponse::IdAuthor(author)) => info.author = Some(author),
                    Ok(UciResponse::Option(option)) => info.options.push(option),
                    Ok(UciResponse::Unknown(_)) => {}
                    Ok(other) => {
                        tracing::trace!(response = %other, "ignoring response during handshake");
                    }
                    Err(error) => {
                        tracing::warn!(%error, line, "ignoring malformed line during handshake");
                    }
                }
                Ok(false)
            },
        )?;
        self.info = info;

        for (name, requested) in [
            ("Threads", self.config.threads),
            ("Hash", self.config.hash_mb),
            ("MultiPV", self.config.multipv),
        ] {
            self.apply_spin_option(name, i64::from(requested))?;
        }
        self.apply_profile_options(self.config.difficulty)?;

        self.wait_ready()
    }

    fn apply_spin_option(&mut self, name: &str, requested: i64) -> Result<()> {
        let Some(advertised) = self.info.option(name) else {
            tracing::debug!(
                option = name,
                "skipping UCI option not advertised by engine"
            );
            return Ok(());
        };
        if advertised.kind != UciOptionKind::Spin {
            tracing::warn!(
                option = name,
                kind = %advertised.kind,
                "skipping UCI option with unexpected non-spin type"
            );
            return Ok(());
        }
        if let (Some(min), Some(max)) = (advertised.min, advertised.max)
            && min > max
        {
            tracing::warn!(
                option = name,
                min,
                max,
                "skipping UCI option with invalid advertised bounds"
            );
            return Ok(());
        }

        let mut effective = requested;
        if let Some(min) = advertised.min {
            let min = i64::from(min);
            if effective < min {
                effective = min;
            }
        }
        if let Some(max) = advertised.max {
            let max = i64::from(max);
            if effective > max {
                effective = max;
            }
        }
        if effective != requested {
            tracing::warn!(
                option = name,
                requested,
                applied = effective,
                min = ?advertised.min,
                max = ?advertised.max,
                "clamping UCI option to advertised range"
            );
        }

        self.process.send_command(&UciCommand::SetOption {
            name: name.to_owned(),
            value: Some(effective.to_string()),
        })
    }

    fn apply_check_option(&mut self, name: &str, value: bool) -> Result<()> {
        let Some(advertised) = self.info.option(name) else {
            tracing::debug!(
                option = name,
                "skipping UCI option not advertised by engine"
            );
            return Ok(());
        };
        if advertised.kind != UciOptionKind::Check {
            tracing::warn!(
                option = name,
                kind = %advertised.kind,
                "skipping UCI option with unexpected non-check type"
            );
            return Ok(());
        }

        self.process.send_command(&UciCommand::SetOption {
            name: name.to_owned(),
            value: Some(if value { "true" } else { "false" }.to_owned()),
        })
    }

    fn apply_profile_options(&mut self, profile: DifficultyProfile) -> Result<()> {
        let params = profile.params();
        tracing::debug!(profile = %profile, ?params, "applying difficulty profile options");
        self.apply_spin_option("Skill Level", i64::from(params.skill_level))?;
        self.apply_check_option("UCI_LimitStrength", params.limit_strength)?;
        if params.limit_strength
            && let Some(elo) = params.target_elo
        {
            self.apply_spin_option("UCI_Elo", i64::from(elo))?;
        }
        Ok(())
    }

    fn wait_ready(&mut self) -> Result<()> {
        self.process.send_command(&UciCommand::IsReady)?;
        let deadline = Instant::now() + self.config.ready_timeout;
        pump_until(
            &mut self.process,
            deadline,
            "waiting for 'readyok'",
            |line| match UciResponse::parse(line) {
                Ok(UciResponse::ReadyOk) => Ok(true),
                Ok(_) => Ok(false),
                Err(error) => {
                    tracing::warn!(%error, line, "ignoring malformed line while waiting for readyok");
                    Ok(false)
                }
            },
        )
    }

    /// Information advertised by the engine during the handshake.
    pub fn info(&self) -> &EngineInfo {
        &self.info
    }

    /// Configuration of this engine session.
    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    /// Underlying child process handle.
    pub fn process(&self) -> &EngineProcess {
        &self.process
    }

    /// Mutable access to the underlying child process handle.
    pub fn process_mut(&mut self) -> &mut EngineProcess {
        &mut self.process
    }

    /// Tells the engine a new game started (`ucinewgame` + `isready`).
    pub fn new_game(&mut self) -> Result<()> {
        self.process.send_command(&UciCommand::UciNewGame)?;
        self.wait_ready()
    }

    /// Applies a [`DifficultyProfile`] using only the options advertised by
    /// the running engine build, then waits for `readyok`.
    pub fn apply_profile(&mut self, profile: DifficultyProfile) -> Result<()> {
        self.apply_profile_options(profile)?;
        self.config.difficulty = profile;
        self.wait_ready()
    }

    /// Sends the UCI `stop` command without waiting for `bestmove`.
    ///
    /// Prefer [`CancelToken`] with [`Engine::search`] for coordinated
    /// cancellation; this method is the raw protocol primitive.
    pub fn stop(&mut self) -> Result<()> {
        self.process.stop()
    }

    /// Runs a search and blocks until `bestmove` arrives, the search times
    /// out, or `cancel` is triggered.
    ///
    /// On cancellation or timeout the engine receives `stop` and is given
    /// [`EngineConfig::stop_timeout`] to answer with `bestmove`. If it does
    /// not answer in time the process is killed and [`EngineError::Timeout`]
    /// is returned. An already-cancelled token returns
    /// [`SearchOutcome::Cancelled`] immediately without starting a search.
    pub fn search(
        &mut self,
        request: &SearchRequest,
        cancel: &CancelToken,
    ) -> Result<SearchResult> {
        let mut info = Vec::new();

        if cancel.is_cancelled() {
            return Ok(SearchResult {
                outcome: SearchOutcome::Cancelled,
                best_move: None,
                ponder: None,
                info,
            });
        }

        self.process.send_command(&UciCommand::Position {
            setup: request.setup.clone(),
            moves: request.moves.clone(),
        })?;
        self.process
            .send_command(&UciCommand::Go(request.limits.clone()))?;

        let search_deadline = Instant::now() + self.config.search_timeout;
        let mut stop_sent = false;
        let mut stop_reason: Option<SearchOutcome> = None;
        let mut stop_deadline: Option<Instant> = None;

        loop {
            let now = Instant::now();

            if !stop_sent {
                let reason = if cancel.is_cancelled() {
                    Some(SearchOutcome::Cancelled)
                } else if now >= search_deadline {
                    Some(SearchOutcome::TimedOut)
                } else {
                    None
                };

                if let Some(reason) = reason {
                    tracing::debug!(outcome = ?reason, "stopping engine search");
                    self.process.send_command(&UciCommand::Stop)?;
                    stop_sent = true;
                    stop_reason = Some(reason);
                    stop_deadline = Some(now + self.config.stop_timeout);
                }
            }

            if let Some(deadline) = stop_deadline
                && Instant::now() >= deadline
            {
                tracing::warn!(
                    pid = self.process.pid(),
                    timeout_ms = self.config.stop_timeout.as_millis() as u64,
                    "engine did not answer 'stop'; killing process"
                );
                let _ = self.process.kill();
                return Err(EngineError::Timeout(format!(
                    "engine did not answer 'stop' within {:?}; process was killed",
                    self.config.stop_timeout
                )));
            }

            let wait_target = stop_deadline.unwrap_or(search_deadline);
            let wait = wait_target
                .saturating_duration_since(Instant::now())
                .min(POLL_SLICE);
            if wait.is_zero() {
                continue;
            }

            if let Some(line) = self.process.recv_line(wait)? {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }

                match UciResponse::parse(line) {
                    Ok(UciResponse::Info(parsed)) => info.push(parsed),
                    Ok(UciResponse::BestMove(best)) => {
                        let outcome = stop_reason.unwrap_or(SearchOutcome::Completed);
                        tracing::debug!(
                            outcome = ?outcome,
                            best_move = ?best.best_move,
                            "engine search finished"
                        );
                        return Ok(SearchResult {
                            outcome,
                            best_move: best.best_move,
                            ponder: best.ponder,
                            info,
                        });
                    }
                    Ok(UciResponse::Unknown(_)) => {}
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(%error, line, "ignoring malformed UCI line during search");
                    }
                }
            }
        }
    }

    /// Ends the session: sends `quit`, waits up to
    /// [`EngineConfig::quit_timeout`], and kills the process if it does not
    /// exit in time.
    pub fn quit(mut self) -> Result<ShutdownOutcome> {
        self.process.shutdown(self.config.quit_timeout)
    }
}

fn pump_until<P>(
    process: &mut EngineProcess,
    deadline: Instant,
    waiting_for: &str,
    mut on_line: P,
) -> Result<()>
where
    P: FnMut(&str) -> Result<bool>,
{
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(EngineError::Timeout(format!(
                "timed out while {waiting_for}"
            )));
        }

        let wait = (deadline - now).min(POLL_SLICE);
        if let Some(line) = process.recv_line(wait)?
            && on_line(line.trim())?
        {
            return Ok(());
        }
    }
}
