pub mod audio;
pub mod error;
pub mod sounds;

#[cfg(test)]
mod tests;

pub use audio::{
    AudioBackend, AudioController, PlaybackOutcome, RodioBackend, UnavailableBackend,
};
pub use error::{AudioError, Result};
pub use sounds::{DEFAULT_SOUNDS_DIR, SoundAsset, SoundCatalog, SoundEvent};
