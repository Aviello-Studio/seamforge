use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("No audio file loaded")]
    NoAudioLoaded,
    #[error("No audio file pending trim")]
    NoPendingAudio,
    #[error("Loop has not been rendered yet")]
    NoLoopRendered,
    #[error("Failed to open file: {0}")]
    Io(#[from] std::io::Error),
    #[error("Failed to decode audio: {0}")]
    Decode(String),
    #[error("Failed to encode WAV: {0}")]
    Encode(String),
    #[error("Invalid range: {0}")]
    InvalidRange(String),
    #[error("Analysis cancelled")]
    Cancelled,
    #[error("Audio device error: {0}")]
    AudioDevice(String),
    #[error("Internal error: {0}")]
    Internal(String),
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
