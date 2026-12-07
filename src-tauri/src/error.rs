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

impl AppError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Io(_) | Self::Encode(_) => "io",
            Self::Decode(_) => "decode",
            Self::NoAudioLoaded | Self::NoPendingAudio => "noAudioLoaded",
            Self::NoLoopRendered => "noLoopRendered",
            Self::InvalidRange(_) => "invalidParams",
            Self::AudioDevice(_) => "audioDevice",
            Self::Cancelled => "cancelled",
            Self::Internal(_) => "internal",
        }
    }
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("AppError", 2)?;
        state.serialize_field("kind", self.kind())?;
        state.serialize_field("message", &self.to_string())?;
        state.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_error_serializes_tagged_kind_and_message() {
        let cases = [
            (
                AppError::Cancelled,
                "cancelled",
                "Analysis cancelled",
            ),
            (
                AppError::NoAudioLoaded,
                "noAudioLoaded",
                "No audio file loaded",
            ),
            (
                AppError::NoPendingAudio,
                "noAudioLoaded",
                "No audio file pending trim",
            ),
            (
                AppError::NoLoopRendered,
                "noLoopRendered",
                "Loop has not been rendered yet",
            ),
            (
                AppError::Decode("corrupt frame".to_string()),
                "decode",
                "Failed to decode audio: corrupt frame",
            ),
            (
                AppError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "missing",
                )),
                "io",
                "Failed to open file: missing",
            ),
            (
                AppError::Encode("bad wav".to_string()),
                "io",
                "Failed to encode WAV: bad wav",
            ),
            (
                AppError::InvalidRange("end <= start".to_string()),
                "invalidParams",
                "Invalid range: end <= start",
            ),
            (
                AppError::AudioDevice("no output".to_string()),
                "audioDevice",
                "Audio device error: no output",
            ),
            (
                AppError::Internal("lock poisoned".to_string()),
                "internal",
                "Internal error: lock poisoned",
            ),
        ];

        for (err, expected_kind, expected_msg) in cases {
            let value = serde_json::to_value(&err).expect("AppError should serialize to JSON");
            assert_eq!(
                value,
                serde_json::json!({
                    "kind": expected_kind,
                    "message": expected_msg,
                })
            );
        }
    }
}
