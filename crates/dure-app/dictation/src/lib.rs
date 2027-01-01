//! Speech to text on this computer.
//!
//! Three parts, each behind its own trait so one can be replaced without the
//! others knowing: an [`Engine`] turns speech into words, an [`AudioSource`]
//! says where the speech comes from, and a [`Fetch`] brings a model's file.
//! [`Dictation`] ties one of each into the only flow the app needs: start,
//! follow the words with [`Dictation::progress`], then stop. Another engine
//! is another [`Engine`] that the app hands over.

mod audio;
mod engine;
mod error;
#[cfg(any(feature = "whisper", test))]
mod filter;
#[cfg(any(feature = "microphone", all(unix, feature = "helper")))]
mod heard;
#[cfg(all(unix, feature = "helper"))]
pub mod helper;
mod live;
#[cfg(feature = "microphone")]
mod microphone;
mod model;
mod session;
mod source;
#[cfg(feature = "whisper")]
mod whisper;

pub use audio::{SPEECH_RATE, Speech};
pub use engine::{Engine, PhraseEnd, Reading, Transcriber, Transcript};
pub use error::{DictationError, DictationFault};
#[cfg(any(feature = "microphone", all(unix, feature = "helper")))]
pub use heard::{FaultSink, Format, Listener};
pub use live::LiveText;
#[cfg(feature = "microphone")]
pub use microphone::Microphone;
pub use model::{Fetch, ModelDescriptor, ModelStore, WhisperModel};
pub use session::{Dictation, MODEL_IDLE};
pub use source::{AudioSource, Captured, Ended, Meter, Recording, Stop};
#[cfg(feature = "whisper")]
pub use whisper::WhisperEngine;
