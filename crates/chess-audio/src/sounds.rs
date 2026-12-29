//! Catalog of game events that have associated sound effects.
//!
//! [`SoundCatalog`] maps every [`SoundEvent`] to a `.wav` file inside a
//! configurable asset directory (by default `assets/sounds`). Resolution is
//! non-fatal: missing files are reported through [`SoundCatalog::resolve`]
//! and [`SoundCatalog::missing_events`] instead of causing errors or panics.

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::error::AudioError;

/// Default directory containing sound assets, relative to the application root.
pub const DEFAULT_SOUNDS_DIR: &str = "assets/sounds";

/// Game events that can trigger a sound effect.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SoundEvent {
    /// A quiet piece move.
    Move,
    /// A capture.
    Capture,
    /// A move that gives check.
    Check,
    /// Castling (kingside or queenside).
    Castling,
    /// End of the game (checkmate, stalemate, draw, resignation, etc.).
    GameOver,
    /// Invalid action or illegal move feedback.
    Error,
}

impl SoundEvent {
    /// Every supported sound event, in catalog order.
    pub const ALL: [SoundEvent; 6] = [
        SoundEvent::Move,
        SoundEvent::Capture,
        SoundEvent::Check,
        SoundEvent::Castling,
        SoundEvent::GameOver,
        SoundEvent::Error,
    ];

    /// Stable identifier used in configuration and logs.
    pub const fn key(self) -> &'static str {
        match self {
            SoundEvent::Move => "move",
            SoundEvent::Capture => "capture",
            SoundEvent::Check => "check",
            SoundEvent::Castling => "castling",
            SoundEvent::GameOver => "game_over",
            SoundEvent::Error => "error",
        }
    }

    /// File name of the sound asset inside a [`SoundCatalog`] directory.
    pub const fn file_name(self) -> &'static str {
        match self {
            SoundEvent::Move => "move.wav",
            SoundEvent::Capture => "capture.wav",
            SoundEvent::Check => "check.wav",
            SoundEvent::Castling => "castling.wav",
            SoundEvent::GameOver => "game_over.wav",
            SoundEvent::Error => "error.wav",
        }
    }

    /// Parses an event from its [`SoundEvent::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|event| event.key() == key)
    }
}

impl fmt::Display for SoundEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl FromStr for SoundEvent {
    type Err = AudioError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_key(s).ok_or_else(|| AudioError::UnknownEvent(s.to_owned()))
    }
}

/// A concrete sound asset (event plus resolved path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundAsset {
    event: SoundEvent,
    path: PathBuf,
}

impl SoundAsset {
    /// The event this asset belongs to.
    pub fn event(&self) -> SoundEvent {
        self.event
    }

    /// File name inside the catalog directory.
    pub fn file_name(&self) -> &'static str {
        self.event.file_name()
    }

    /// Full path to the asset file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns `true` when the file exists and is a regular file.
    pub fn exists(&self) -> bool {
        self.path.is_file()
    }
}

/// Maps sound events to files inside a root directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundCatalog {
    root: PathBuf,
}

impl SoundCatalog {
    /// Creates a catalog whose assets live in `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Root directory of the catalog.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Path of the asset for `event`, whether or not the file exists.
    pub fn path_for(&self, event: SoundEvent) -> PathBuf {
        self.root.join(event.file_name())
    }

    /// Asset descriptor for `event`.
    pub fn asset_for(&self, event: SoundEvent) -> SoundAsset {
        SoundAsset {
            event,
            path: self.path_for(event),
        }
    }

    /// Returns the asset for `event` if its file exists.
    pub fn resolve(&self, event: SoundEvent) -> Option<SoundAsset> {
        let asset = self.asset_for(event);
        asset.exists().then_some(asset)
    }

    /// Returns `true` if the asset file for `event` exists.
    pub fn exists(&self, event: SoundEvent) -> bool {
        self.path_for(event).is_file()
    }

    /// Lists events whose asset files are missing, in [`SoundEvent::ALL`] order.
    pub fn missing_events(&self) -> Vec<SoundEvent> {
        SoundEvent::ALL
            .into_iter()
            .filter(|&event| !self.exists(event))
            .collect()
    }
}

impl Default for SoundCatalog {
    fn default() -> Self {
        Self::new(DEFAULT_SOUNDS_DIR)
    }
}
