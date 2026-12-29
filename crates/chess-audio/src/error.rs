use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio device unavailable: {0}")]
    DeviceUnavailable(String),

    #[error("failed to play sound: {0}")]
    PlaybackFailed(String),

    #[error("unknown sound event: {0}")]
    UnknownEvent(String),

    #[error("audio error: {0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, AudioError>;
