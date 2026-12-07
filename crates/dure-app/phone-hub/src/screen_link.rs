//! The link between a hub the backend hosts and the desktop's screen.
//!
//! The screen answers what only it can: source control, launches, accounts,
//! settings, staged files, and what it reaches over SSH. [`wire`] is what the
//! two say to each other.

pub mod wire;
