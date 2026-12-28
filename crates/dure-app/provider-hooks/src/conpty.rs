//! What a Windows ConPTY keeps from the Host of a provider's program, and what
//! the program can be asked to do about it (#4750).
//!
//! A ConPTY is a terminal of its own between the program and the Host. Measured
//! with Claude Code 2.1.358 on Windows Server 2025:
//!
//! - It answers the device-attributes query (`CSI c`) itself, at once. Claude
//!   Code sends that query last to learn which of its questions before it a
//!   terminal left unanswered, so the Host's answer to `OSC 7501;?` comes too
//!   late and Claude Code never reports its program status.
//! - It passes on where the cursor stands only while the cursor shows. Claude
//!   Code hides it and draws a block of its own instead, only while the terminal
//!   has the focus, so the Host's cursor stays wherever the last text was drawn.

/// The environment that makes a program show where its input stands. Claude Code
/// then keeps the terminal's own cursor at its input, also without the focus.
/// Every terminal gets it: a person may start the program from a shell.
pub const VISIBLE_CURSOR_ENVIRONMENT: &[(&str, &str)] = &[("CLAUDE_CODE_NATIVE_CURSOR", "1")];

/// Whether `provider`'s program reports a status on other terminals, so that
/// its silence behind a ConPTY says nothing about it.
#[must_use]
pub fn silences_status(provider: &str) -> bool {
    provider == "claude"
}
