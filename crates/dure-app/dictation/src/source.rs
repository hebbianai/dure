use std::sync::Arc;

use crate::DictationError;

/// Sound as a device gave it: interleaved frames at the device's own rate.
#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    pub samples: Vec<f32>,
    pub channels: u16,
    pub sample_rate: u32,
}

/// Where speech comes from: the microphone in the app, a file in a test.
pub trait AudioSource: Send {
    fn start(&mut self) -> Result<Box<dyn Recording>, DictationError>;
}

/// What a recording that is going on shows. It is read from any thread and
/// never waits for the recording.
pub trait Meter: Send + Sync {
    /// How loud the last moment was, 0 to 1.
    fn level(&self) -> f32;
    /// Whether nothing more is heard: the device stopped, or the recording is
    /// as long as one may be.
    fn ended(&self) -> bool;
}

/// One recording that is going on. Dropping it stops the device and throws
/// the sound away.
pub trait Recording: Send {
    fn meter(&self) -> Arc<dyn Meter>;
    /// Stops the device and hands over everything it heard.
    fn finish(self: Box<Self>) -> Result<Captured, DictationError>;
}
