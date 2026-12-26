//! Speech to text on this computer.
//!
//! Three parts, each behind its own trait so one can be replaced without the
//! others knowing: an [`Engine`] turns speech into words, an [`AudioSource`]
//! says where the speech comes from, and a [`Fetch`] brings a model's file.
//! [`Dictation`] ties one of each into the only flow the app needs: start,
//! then stop and read what was said. The engine that runs is chosen by its
//! id, so a second engine is a new `Engine` in the list the app hands over.

mod audio;
mod engine;
mod error;
#[cfg(any(feature = "microphone", all(unix, feature = "helper")))]
mod heard;
#[cfg(all(unix, feature = "helper"))]
pub mod helper;
#[cfg(feature = "microphone")]
mod microphone;
mod model;
mod session;
mod source;
#[cfg(feature = "whisper")]
mod whisper;

pub use audio::{SPEECH_RATE, Speech};
pub use engine::{Engine, Transcriber, Transcript};
pub use error::DictationError;
#[cfg(any(feature = "microphone", all(unix, feature = "helper")))]
pub use heard::{Format, Listener};
#[cfg(feature = "microphone")]
pub use microphone::Microphone;
pub use model::{Fetch, ModelDescriptor, ModelStore};
pub use session::Dictation;
pub use source::{AudioSource, Captured, Meter, Recording};
#[cfg(feature = "whisper")]
pub use whisper::WhisperEngine;
