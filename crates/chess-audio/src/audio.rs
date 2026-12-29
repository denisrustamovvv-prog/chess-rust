//! Playback controller with graceful degradation.
//!
//! [`AudioController`] never panics and never blocks gameplay because of audio
//! problems:
//!
//! - when muted (or volume is zero) playback is skipped and
//!   [`PlaybackOutcome::Muted`] is returned;
//! - when an asset file is missing, the event is skipped and
//!   [`PlaybackOutcome::MissingAsset`] is returned;
//! - when the backend reports no output device, or a playback attempt fails,
//!   the controller enters a silent fallback mode ([`AudioController::fallback_active`])
//!   and returns [`PlaybackOutcome::Unavailable`] until the device is refreshed
//!   with [`AudioController::refresh_output`].
//!
//! Actual output is delegated to an [`AudioBackend`] implementation, so the
//! controller can be used with a platform backend, with
//! [`UnavailableBackend`] (always silent), or with a test double.

use std::path::Path;

use crate::error::{AudioError, Result};
use crate::sounds::{SoundCatalog, SoundEvent};

/// What happened to a playback request.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackOutcome {
    /// The backend accepted the sound for playback.
    Played,
    /// Sound is muted or the volume is zero.
    Muted,
    /// The catalog has no asset file for the event.
    MissingAsset,
    /// No output device is available; the controller is in silent fallback.
    Unavailable,
}

/// Sink that performs the actual sound output.
pub trait AudioBackend {
    /// Returns whether an output device is currently usable.
    fn is_available(&mut self) -> bool {
        true
    }

    /// Plays the sound file at `asset` for `event` with `volume` in `0.0..=1.0`.
    fn play(&mut self, event: SoundEvent, asset: &Path, volume: f32) -> Result<()>;
}

/// Backend used when no audio output is configured or available.
///
/// It always reports the device as unavailable and never produces sound.
#[derive(Copy, Clone, Debug, Default)]
pub struct UnavailableBackend;

impl AudioBackend for UnavailableBackend {
    fn is_available(&mut self) -> bool {
        false
    }

    fn play(&mut self, _event: SoundEvent, _asset: &Path, _volume: f32) -> Result<()> {
        Err(AudioError::DeviceUnavailable(
            "no audio output backend is configured".to_owned(),
        ))
    }
}

/// Stateful sound controller with mute, volume, and fallback handling.
pub struct AudioController {
    catalog: SoundCatalog,
    backend: Box<dyn AudioBackend>,
    muted: bool,
    volume: f32,
    fallback: bool,
}

impl AudioController {
    /// Creates a controller and probes the backend for an output device.
    ///
    /// If the device is unavailable the controller starts in silent fallback
    /// mode instead of failing.
    pub fn new(catalog: SoundCatalog, mut backend: Box<dyn AudioBackend>) -> Self {
        let fallback = !backend.is_available();
        if fallback {
            tracing::warn!(
                catalog_root = %catalog.root().display(),
                "audio output is unavailable; starting in silent fallback mode"
            );
        }

        Self {
            catalog,
            backend,
            muted: false,
            volume: 1.0,
            fallback,
        }
    }

    /// Creates a controller with [`UnavailableBackend`].
    ///
    /// Useful when audio output is not configured; every playback request
    /// safely returns [`PlaybackOutcome::Unavailable`].
    pub fn silent(catalog: SoundCatalog) -> Self {
        Self::new(catalog, Box::new(UnavailableBackend))
    }

    /// Requests playback of `event`.
    ///
    /// This method never panics and never propagates backend failures; inspect
    /// the returned [`PlaybackOutcome`] to distinguish played, muted, missing,
    /// and unavailable sounds.
    pub fn play(&mut self, event: SoundEvent) -> PlaybackOutcome {
        if self.muted || self.volume <= 0.0 {
            return PlaybackOutcome::Muted;
        }

        if self.fallback {
            return PlaybackOutcome::Unavailable;
        }

        let asset = self.catalog.asset_for(event);
        if !asset.exists() {
            tracing::debug!(
                event = %event,
                path = %asset.path().display(),
                "sound asset is missing; skipping playback"
            );
            return PlaybackOutcome::MissingAsset;
        }

        match self.backend.play(event, asset.path(), self.volume) {
            Ok(()) => PlaybackOutcome::Played,
            Err(error) => {
                tracing::warn!(
                    event = %event,
                    %error,
                    "sound playback failed; switching to silent fallback mode"
                );
                self.fallback = true;
                PlaybackOutcome::Unavailable
            }
        }
    }

    /// The sound catalog used by this controller.
    pub fn catalog(&self) -> &SoundCatalog {
        &self.catalog
    }

    /// Whether the user explicitly muted sound.
    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Sets the explicit mute flag.
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    /// Toggles the explicit mute flag and returns the new state.
    pub fn toggle_muted(&mut self) -> bool {
        self.muted = !self.muted;
        self.muted
    }

    /// Whether sound output is currently disabled because the backend or
    /// device is unavailable.
    pub fn fallback_active(&self) -> bool {
        self.fallback
    }

    /// Whether playback would currently be silent (muted, zero volume, or
    /// fallback mode).
    pub fn is_silent(&self) -> bool {
        self.muted || self.fallback || self.volume <= 0.0
    }

    /// Current playback volume in `0.0..=1.0`.
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Sets playback volume, clamped to `0.0..=1.0`.
    ///
    /// Non-finite values (`NaN`, infinities) are ignored.
    pub fn set_volume(&mut self, volume: f32) {
        if volume.is_finite() {
            self.volume = volume.clamp(0.0, 1.0);
        }
    }

    /// Re-probes the backend for an available output device.
    ///
    /// Returns `true` if the device is available; a previously engaged
    /// fallback is cleared in that case.
    pub fn refresh_output(&mut self) -> bool {
        let available = self.backend.is_available();
        if available {
            if self.fallback {
                tracing::info!("audio output is available; leaving silent fallback mode");
            }
            self.fallback = false;
        } else {
            self.fallback = true;
        }
        available
    }
}
