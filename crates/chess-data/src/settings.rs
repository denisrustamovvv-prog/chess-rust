//! Application settings stored as TOML.

use serde::{Deserialize, Serialize};

use crate::error::{DataError, Result};

/// Current settings schema version.
pub const SETTINGS_VERSION: u32 = 1;

/// Upper bound for the piece animation duration.
pub const MAX_ANIMATION_MS: u32 = 5_000;

/// Valid identifiers for [`AppSettings::engine_difficulty`].
pub const VALID_ENGINE_DIFFICULTIES: [&str; 5] = ["beginner", "easy", "medium", "hard", "expert"];

/// Lower bound for [`AppSettings::engine_move_time_ms`].
pub const MIN_ENGINE_MOVE_TIME_MS: u64 = 50;

/// Upper bound for [`AppSettings::engine_move_time_ms`].
pub const MAX_ENGINE_MOVE_TIME_MS: u64 = 60_000;

/// Default per-move search time for the chess engine, in milliseconds.
pub const DEFAULT_ENGINE_MOVE_TIME_MS: u64 = 1_000;

/// Persistent application settings.
///
/// Missing fields are filled from [`AppSettings::default`] when loading
/// partial TOML. Unknown fields and unsupported versions are rejected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppSettings {
    pub version: u32,
    pub board_theme: String,
    pub piece_set: String,
    pub show_coordinates: bool,
    pub animation_ms: u32,
    pub sound_enabled: bool,
    pub sound_volume: u8,
    pub engine_difficulty: String,
    pub engine_move_time_ms: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            board_theme: "classic".to_owned(),
            piece_set: "default".to_owned(),
            show_coordinates: true,
            animation_ms: 200,
            sound_enabled: true,
            sound_volume: 70,
            engine_difficulty: "medium".to_owned(),
            engine_move_time_ms: DEFAULT_ENGINE_MOVE_TIME_MS,
        }
    }
}

impl AppSettings {
    /// Checks version and value ranges.
    pub fn validate(&self) -> Result<()> {
        if self.version != SETTINGS_VERSION {
            return Err(DataError::InvalidSettings(format!(
                "unsupported settings version {} (expected {})",
                self.version, SETTINGS_VERSION
            )));
        }

        if self.board_theme.trim().is_empty() {
            return Err(DataError::InvalidSettings(
                "board_theme must not be empty".to_owned(),
            ));
        }

        if self.piece_set.trim().is_empty() {
            return Err(DataError::InvalidSettings(
                "piece_set must not be empty".to_owned(),
            ));
        }

        if self.animation_ms > MAX_ANIMATION_MS {
            return Err(DataError::InvalidSettings(format!(
                "animation_ms must be at most {MAX_ANIMATION_MS} (got {})",
                self.animation_ms
            )));
        }

        if self.sound_volume > 100 {
            return Err(DataError::InvalidSettings(format!(
                "sound_volume must be between 0 and 100 (got {})",
                self.sound_volume
            )));
        }

        if !VALID_ENGINE_DIFFICULTIES.contains(&self.engine_difficulty.as_str()) {
            return Err(DataError::InvalidSettings(format!(
                "unsupported engine_difficulty '{}' (expected one of: {})",
                self.engine_difficulty,
                VALID_ENGINE_DIFFICULTIES.join(", ")
            )));
        }

        if !(MIN_ENGINE_MOVE_TIME_MS..=MAX_ENGINE_MOVE_TIME_MS).contains(&self.engine_move_time_ms)
        {
            return Err(DataError::InvalidSettings(format!(
                "engine_move_time_ms must be between {MIN_ENGINE_MOVE_TIME_MS} and {MAX_ENGINE_MOVE_TIME_MS} (got {})",
                self.engine_move_time_ms
            )));
        }

        Ok(())
    }

    /// Parses and validates settings from a TOML string.
    pub fn from_toml_str(input: &str) -> Result<Self> {
        let settings: Self = toml::from_str(input)
            .map_err(|error| DataError::InvalidSettings(format!("invalid TOML: {error}")))?;
        settings.validate()?;
        Ok(settings)
    }

    /// Validates and serializes settings to TOML.
    pub fn to_toml_string(&self) -> Result<String> {
        self.validate()?;
        toml::to_string_pretty(self)
            .map_err(|error| DataError::InvalidSettings(format!("cannot serialize TOML: {error}")))
    }
}
