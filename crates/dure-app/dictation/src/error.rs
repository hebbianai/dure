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
    /// The person cancelled an in-progress model download.
    ModelDownloadCancelled,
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
            Self::ModelDownloadCancelled => "model_download_cancelled",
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

/// Closed, log-safe classification of dictation faults for `dure diagnostics`.
///
/// Only the fault kind is recorded — never sound, transcript text, paths, or
/// free-text OS messages.
macro_rules! dictation_faults {
    ($($(#[$meta:meta])* $variant:ident => $code:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(usize)]
        pub enum DictationFault {
            $($variant,)+
        }

        impl DictationFault {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];
            #[cfg(any(test, feature = "microphone", all(unix, feature = "helper")))]
            pub const COUNT: usize = Self::ALL.len();

            #[cfg(any(test, feature = "microphone", all(unix, feature = "helper")))]
            pub(crate) const fn index(self) -> usize {
                self as usize
            }

            pub const fn code(self) -> &'static str {
                match self {
                    $(
                        $(#[$meta])*
                        Self::$variant => $code,
                    )+
                }
            }
        }
    };
}

dictation_faults! {
    // Stream faults the recording survives (`cpal::ErrorKind`).
    Xrun => "xrun",
    // Not a refusal: realtime_denied
    RealtimeDenied => "realtime_denied",
    // Not a refusal: device_changed
    DeviceChanged => "device_changed",
    // Stream or open faults that stop or prevent recording (`cpal::ErrorKind`).
    DeviceBusy => "device_busy",
    DeviceNotAvailable => "device_not_available",
    // Not a refusal: host_unavailable
    HostUnavailable => "host_unavailable",
    InvalidInput => "invalid_input",
    PermissionDenied => "permission_denied",
    ResourceExhausted => "resource_exhausted",
    StreamInvalidated => "stream_invalidated",
    UnsupportedConfig => "unsupported_config",
    UnsupportedOperation => "unsupported_operation",
    BackendError => "backend_error",
    Other => "other",
    // Helper / recording lifecycle faults.
    // Not a refusal: sound_timeout
    SoundTimeout => "sound_timeout",
    HelperEnded => "helper_ended",
    HelperIo => "helper_io",
    Unfollowed => "unfollowed",
    // Session / model / engine faults (`DictationError`).
    MicrophoneMissing => "microphone_missing",
    // Not a refusal: microphone_unavailable
    MicrophoneUnavailable => "microphone_unavailable",
    MicrophoneNotAllowed => "microphone_needs_permission",
    RecordingFailed => "recording_failed",
    ModelMissing => "model_missing",
    ModelDownloadFailed => "model_download_failed",
    ModelCorrupt => "model_corrupt",
    EngineFailed => "engine_failed",
    EngineUnsupported => "engine_unsupported",
}

impl DictationFault {
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|fault| fault.code() == code)
    }

    /// Reads a leading `<code>: ...` or exact `<code>` tag from a detail string.
    pub fn from_detail(detail: &str) -> Option<Self> {
        let token = detail.split_once(':').map_or(detail, |(head, _)| head);
        Self::parse(token.trim())
    }

    /// Classifies a `DictationError` for diagnostics; returns `None` for normal
    /// turn-control refusals (`AlreadyRecording`, `NotRecording`).
    pub fn from_error(error: &DictationError) -> Option<Self> {
        match error {
            DictationError::MicrophoneMissing => Some(Self::MicrophoneMissing),
            DictationError::MicrophoneNotAllowed => Some(Self::MicrophoneNotAllowed),
            DictationError::MicrophoneUnavailable(detail) => {
                Self::from_detail(detail).or(Some(Self::MicrophoneUnavailable))
            }
            DictationError::RecordingFailed(detail) => {
                Self::from_detail(detail).or(Some(Self::RecordingFailed))
            }
            DictationError::ModelMissing => Some(Self::ModelMissing),
            DictationError::ModelDownloadFailed(_) => Some(Self::ModelDownloadFailed),
            DictationError::ModelCorrupt => Some(Self::ModelCorrupt),
            DictationError::EngineFailed(_) => Some(Self::EngineFailed),
            DictationError::EngineUnsupported => Some(Self::EngineUnsupported),
            DictationError::AlreadyRecording
            | DictationError::NotRecording
            | DictationError::ModelDownloadCancelled => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fault_round_trips_its_code_and_has_a_distinct_index() {
        let mut codes = std::collections::HashSet::new();
        for (position, fault) in DictationFault::ALL.iter().copied().enumerate() {
            assert_eq!(fault.index(), position);
            let code = fault.code();
            assert!(codes.insert(code), "duplicate code {code}");
            assert!(
                code.bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
                "non-snake_case code {code}"
            );
            assert_eq!(DictationFault::parse(code), Some(fault));
            assert_eq!(
                DictationFault::from_detail(&format!("{code}: extra os detail")),
                Some(fault)
            );
        }
        assert_eq!(DictationFault::from_detail("free text: message"), None);
    }

    #[test]
    fn classifies_errors_using_detail_tags_without_logging_turn_control() {
        assert_eq!(
            DictationFault::from_error(&DictationError::RecordingFailed(
                "device_not_available: unplugged".into()
            )),
            Some(DictationFault::DeviceNotAvailable)
        );
        assert_eq!(
            DictationFault::from_error(&DictationError::RecordingFailed("unknown".into())),
            Some(DictationFault::RecordingFailed)
        );
        assert_eq!(
            DictationFault::from_error(&DictationError::MicrophoneUnavailable(
                "device_busy: busy".into()
            )),
            Some(DictationFault::DeviceBusy)
        );
        assert_eq!(
            DictationFault::from_error(&DictationError::AlreadyRecording),
            None
        );
        assert_eq!(
            DictationFault::from_error(&DictationError::NotRecording),
            None
        );
        assert_eq!(
            DictationFault::from_error(&DictationError::ModelDownloadCancelled),
            None
        );
    }
}
