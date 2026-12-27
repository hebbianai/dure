//! Where a system says which folder is the person's own.

/// The environment variable that names it. A terminal on Windows may set `HOME`
/// too, to a path only that terminal understands.
pub const VARIABLE: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
