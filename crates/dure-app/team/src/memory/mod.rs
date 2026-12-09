//! Both roles held in memory, and the link between them in one process. Only
//! tests have them: a production build has no `memory` feature.
//!
//! The contract tests run against these with no adapter, and a store adapter
//! is correct when it behaves as they do. Nothing here decides anything: the
//! stores answer the facts traits and apply changes, and the link only
//! carries what one role produced to the other.

mod cursors;
mod home;
mod host;
mod keys;
mod link;

pub use cursors::PlainCursors;
pub use home::MemoryHome;
pub use host::{Ids, MemoryHost};
pub use keys::NoKeys;
pub use link::{Link, LinkRefusal};
