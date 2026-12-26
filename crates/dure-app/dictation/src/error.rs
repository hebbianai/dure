use std::fmt;

/// Why dictation could not go on. `code` is what a client shows words for;
/// the detail is for a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictationError {
    /// The system has no microphone to give.
    MicrophoneMissing,
    /// The microphone did not open.
    MicrophoneUnavailable(String),
    /// The person has not allowed the microphone in the system's settings.
    MicrophoneNotAllowed,
    /// The microphone stopped while it was being recorded.
    RecordingFailed(String),
    /// `start` while a recording is going on.
    AlreadyRecording,
    /// `stop` with no recording going on.
    NotRecording,
    /// The engine's model is not on this computer yet.
    ModelMissing,
    /// The model's file could not be fetched or written.
    ModelDownloadFailed(String),
    /// What arrived is not the file the model's digest names.
    ModelCorrupt,
    /// The engine could not load the model or read the speech.
    EngineFailed(String),
    /// This computer cannot run the engine.
    EngineUnsupported,
}

impl DictationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::MicrophoneMissing => "microphone_missing",
            // The system's report that no device opened, not a stop of ours.
            // Not a refusal: microphone_unavailable
            Self::MicrophoneUnavailable(_) => "microphone_unavailable",
            Self::MicrophoneNotAllowed => "microphone_needs_permission",
            Self::RecordingFailed(_) => "recording_failed",
            Self::AlreadyRecording => "already_recording",
            Self::NotRecording => "not_recording",
            Self::ModelMissing => "model_missing",
            Self::ModelDownloadFailed(_) => "model_download_failed",
            Self::ModelCorrupt => "model_corrupt",
            Self::EngineFailed(_) => "engine_failed",
            Self::EngineUnsupported => "engine_unsupported",
        }
    }
}

impl fmt::Display for DictationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MicrophoneUnavailable(detail)
            | Self::RecordingFailed(detail)
            | Self::ModelDownloadFailed(detail)
            | Self::EngineFailed(detail) => write!(f, "{}: {detail}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for DictationError {}
