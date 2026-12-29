//! Configuration for launching a UCI chess engine.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use crate::error::{EngineError, Result};

/// Default number of search threads.
pub const DEFAULT_THREADS: u32 = 1;
/// Default hash table size in megabytes.
pub const DEFAULT_HASH_MB: u32 = 16;
/// Default number of principal variations reported by the engine.
pub const DEFAULT_MULTIPV: u32 = 1;
/// Default time budget per engine move, in milliseconds.
pub const DEFAULT_MOVE_TIME_MS: u64 = 1_000;

/// Upper bound for the `Threads` option.
pub const MAX_THREADS: u32 = 512;
/// Upper bound for the `Hash` option (1 TiB, in MiB).
pub const MAX_HASH_MB: u32 = 1_048_576;
/// Upper bound for the `MultiPV` option.
pub const MAX_MULTIPV: u32 = 256;
/// Lower bound for a custom per-move search time, in milliseconds.
pub const MIN_MOVE_TIME_MS: u64 = 50;
/// Upper bound for a custom per-move search time, in milliseconds.
pub const MAX_MOVE_TIME_MS: u64 = 60_000;

/// Target UCI strength parameters associated with a [`DifficultyProfile`].
///
/// Actual playing strength depends on the Stockfish build, hardware, and
/// search time; options not advertised by the engine in response to `uci` are
/// skipped, and numeric values are clamped to the engine's advertised bounds.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ProfileParams {
    /// Target value for `Skill Level` (when advertised by the engine).
    pub skill_level: u32,
    /// Target value for `UCI_LimitStrength` (when advertised by the engine).
    pub limit_strength: bool,
    /// Target value for `UCI_Elo` when `limit_strength` is `true`.
    pub target_elo: Option<u32>,
    /// Suggested per-move search time in milliseconds for this profile.
    pub default_move_time_ms: u64,
}

/// Human-friendly engine difficulty presets.
///
/// No exact Elo rating is guaranteed: real playing strength depends on the
/// Stockfish version, hardware, and configured move time.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum DifficultyProfile {
    Beginner,
    Easy,
    #[default]
    Medium,
    Hard,
    Expert,
}

impl DifficultyProfile {
    /// All supported profiles from weakest to strongest.
    pub const ALL: [DifficultyProfile; 5] = [
        Self::Beginner,
        Self::Easy,
        Self::Medium,
        Self::Hard,
        Self::Expert,
    ];

    /// Stable identifier used in configuration files and logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Beginner => "beginner",
            Self::Easy => "easy",
            Self::Medium => "medium",
            Self::Hard => "hard",
            Self::Expert => "expert",
        }
    }

    /// Parses a profile identifier (case-insensitive).
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "beginner" => Ok(Self::Beginner),
            "easy" => Ok(Self::Easy),
            "medium" => Ok(Self::Medium),
            "hard" => Ok(Self::Hard),
            "expert" => Ok(Self::Expert),
            other => Err(EngineError::InvalidConfig(format!(
                "unknown difficulty profile '{other}' (expected beginner, easy, medium, hard, or expert)"
            ))),
        }
    }

    /// Target UCI parameters for this profile.
    pub const fn params(self) -> ProfileParams {
        match self {
            Self::Beginner => ProfileParams {
                skill_level: 1,
                limit_strength: true,
                target_elo: Some(1350),
                default_move_time_ms: 250,
            },
            Self::Easy => ProfileParams {
                skill_level: 5,
                limit_strength: true,
                target_elo: Some(1500),
                default_move_time_ms: 400,
            },
            Self::Medium => ProfileParams {
                skill_level: 10,
                limit_strength: true,
                target_elo: Some(1800),
                default_move_time_ms: 800,
            },
            Self::Hard => ProfileParams {
                skill_level: 15,
                limit_strength: true,
                target_elo: Some(2200),
                default_move_time_ms: 1_200,
            },
            Self::Expert => ProfileParams {
                skill_level: 20,
                limit_strength: false,
                target_elo: None,
                default_move_time_ms: 2_000,
            },
        }
    }

    /// Suggested per-move search time in milliseconds for this profile.
    pub const fn default_move_time_ms(self) -> u64 {
        self.params().default_move_time_ms
    }
}

impl fmt::Display for DifficultyProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DifficultyProfile {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// Default timeout for the `uci` / `uciok` handshake.
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Default timeout for `isready` / `readyok`.
pub const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(5);
/// Default hard upper bound for waiting for `bestmove` during a search.
pub const DEFAULT_SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
/// Default time given to an engine to answer `stop` before the process is killed.
pub const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// Default time given to an engine to exit after `quit` before it is killed.
pub const DEFAULT_QUIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Parameters used to launch and talk to a UCI engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    /// Path to the engine executable (or executable name resolved via `PATH`).
    pub binary_path: PathBuf,
    /// Value for the UCI `Threads` option.
    pub threads: u32,
    /// Value for the UCI `Hash` option, in megabytes.
    pub hash_mb: u32,
    /// Value for the UCI `MultiPV` option.
    pub multipv: u32,
    /// Difficulty preset applied during initialization (only advertised options are sent).
    pub difficulty: DifficultyProfile,
    /// Per-move search time budget used by callers, in milliseconds.
    pub move_time_ms: u64,
    /// Maximum time to wait for `uciok` after sending `uci`.
    pub handshake_timeout: Duration,
    /// Maximum time to wait for `readyok` after sending `isready`.
    pub ready_timeout: Duration,
    /// Hard upper bound for waiting for `bestmove` after sending `go`.
    pub search_timeout: Duration,
    /// Time to wait for `bestmove` after sending `stop` before killing the process.
    pub stop_timeout: Duration,
    /// Time to wait for the process to exit after `quit` before killing it.
    pub quit_timeout: Duration,
}

impl EngineConfig {
    /// Creates a configuration with default engine options and timeouts.
    pub fn new(binary_path: impl Into<PathBuf>) -> Self {
        Self {
            binary_path: binary_path.into(),
            threads: DEFAULT_THREADS,
            hash_mb: DEFAULT_HASH_MB,
            multipv: DEFAULT_MULTIPV,
            difficulty: DifficultyProfile::default(),
            move_time_ms: DEFAULT_MOVE_TIME_MS,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            ready_timeout: DEFAULT_READY_TIMEOUT,
            search_timeout: DEFAULT_SEARCH_TIMEOUT,
            stop_timeout: DEFAULT_STOP_TIMEOUT,
            quit_timeout: DEFAULT_QUIT_TIMEOUT,
        }
    }

    /// Sets the `Threads` option.
    pub fn with_threads(mut self, threads: u32) -> Self {
        self.threads = threads;
        self
    }

    /// Sets the `Hash` option in megabytes.
    pub fn with_hash_mb(mut self, hash_mb: u32) -> Self {
        self.hash_mb = hash_mb;
        self
    }

    /// Sets the `MultiPV` option.
    pub fn with_multipv(mut self, multipv: u32) -> Self {
        self.multipv = multipv;
        self
    }

    /// Sets the difficulty profile applied during engine initialization.
    pub fn with_difficulty(mut self, difficulty: DifficultyProfile) -> Self {
        self.difficulty = difficulty;
        self
    }

    /// Sets the per-move search time budget in milliseconds.
    pub fn with_move_time_ms(mut self, move_time_ms: u64) -> Self {
        self.move_time_ms = move_time_ms;
        self
    }

    /// Sets the handshake timeout.
    pub fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    /// Sets the readiness timeout.
    pub fn with_ready_timeout(mut self, timeout: Duration) -> Self {
        self.ready_timeout = timeout;
        self
    }

    /// Sets the hard search timeout.
    pub fn with_search_timeout(mut self, timeout: Duration) -> Self {
        self.search_timeout = timeout;
        self
    }

    /// Sets the timeout for answering `stop`.
    pub fn with_stop_timeout(mut self, timeout: Duration) -> Self {
        self.stop_timeout = timeout;
        self
    }

    /// Sets the timeout for exiting after `quit`.
    pub fn with_quit_timeout(mut self, timeout: Duration) -> Self {
        self.quit_timeout = timeout;
        self
    }

    /// Validates the executable path, option ranges, and timeouts.
    pub fn validate(&self) -> Result<()> {
        if self.binary_path.as_os_str().is_empty() {
            return Err(EngineError::InvalidConfig(
                "binary_path must not be empty".to_owned(),
            ));
        }

        if self.binary_path.to_string_lossy().contains('\0') {
            return Err(EngineError::InvalidConfig(
                "binary_path must not contain NUL characters".to_owned(),
            ));
        }

        if !(1..=MAX_THREADS).contains(&self.threads) {
            return Err(EngineError::InvalidConfig(format!(
                "threads must be between 1 and {MAX_THREADS} (got {})",
                self.threads
            )));
        }

        if !(1..=MAX_HASH_MB).contains(&self.hash_mb) {
            return Err(EngineError::InvalidConfig(format!(
                "hash_mb must be between 1 and {MAX_HASH_MB} (got {})",
                self.hash_mb
            )));
        }

        if !(1..=MAX_MULTIPV).contains(&self.multipv) {
            return Err(EngineError::InvalidConfig(format!(
                "multipv must be between 1 and {MAX_MULTIPV} (got {})",
                self.multipv
            )));
        }

        if !(MIN_MOVE_TIME_MS..=MAX_MOVE_TIME_MS).contains(&self.move_time_ms) {
            return Err(EngineError::InvalidConfig(format!(
                "move_time_ms must be between {MIN_MOVE_TIME_MS} and {MAX_MOVE_TIME_MS} (got {})",
                self.move_time_ms
            )));
        }

        for (name, timeout) in [
            ("handshake_timeout", self.handshake_timeout),
            ("ready_timeout", self.ready_timeout),
            ("search_timeout", self.search_timeout),
            ("stop_timeout", self.stop_timeout),
            ("quit_timeout", self.quit_timeout),
        ] {
            if timeout.is_zero() {
                return Err(EngineError::InvalidConfig(format!(
                    "{name} must be greater than zero"
                )));
            }
        }

        Ok(())
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self::new("stockfish")
    }
}
