//! Where a system says which folder is the person's own.

use std::ffi::OsString;
use std::path::PathBuf;

/// The environment variable that names it. A terminal on Windows may set `HOME`
/// too, to a path only that terminal understands.
pub const VARIABLE: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// The person's folder, when the system names one.
#[must_use]
pub fn folder() -> Option<PathBuf> {
    named(std::env::var_os(VARIABLE))
}

fn named(home: Option<OsString>) -> Option<PathBuf> {
    home.filter(|home| !home.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_name_is_no_folder() {
        assert_eq!(named(None), None);
        assert_eq!(named(Some(OsString::new())), None);
        assert_eq!(named(Some("/home/test".into())), Some("/home/test".into()));
    }
}
