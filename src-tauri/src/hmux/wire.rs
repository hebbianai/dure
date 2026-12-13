//! The Hmux wire the desktop frontend reads: session summaries, Observer
//! records and pane-stream records, with their pure projections from
//! `hmux_client` descriptors.
//!
//! Both crate roots compile this module at `crate::hmux::wire`: `lib.rs`
//! (macOS and Linux) through `hmux/mod.rs`, and the Windows tree in
//! `main.rs` directly. It holds no process, transport or credential
//! mechanics. A platform supplies the facts only its runtime manager knows
//! through [`session::SessionPlatform`], and a caller that binds credentials
//! observes a conversation identity before its record is encoded.

pub(crate) mod observer;
pub(crate) mod retirement;
pub(crate) mod session;
pub(crate) mod stream;
#[cfg(test)]
mod tests;

/// The bound every opaque identifier from the frontend meets before it
/// reaches Hmux: a session, workspace, observer or generation id.
pub(crate) fn validate_identifier(name: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(format!("{name} must be a bounded non-control string"));
    }
    Ok(())
}
