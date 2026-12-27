//! How a managed provider tells its Host how the program it ran ended.
//!
//! The Host names one private file per provider launch in
//! [`HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV`]. A provider that runs another
//! program, such as Dure's Claude relay, leaves one JSON
//! [`ProviderExitDiagnostic`](hmux_session_protocol::exit::ProviderExitDiagnostic)
//! there with `leave_provider_exit_diagnostic` before it exits. The Host reads
//! it once after the provider has exited and keeps it only with the session's
//! recorded failure.

use hmux_session_protocol::exit::ProviderExitDiagnostic;

/// The path of a managed provider's private file for its exit diagnostic.
pub const HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV: &str = "HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE";

/// Leaves `diagnostic` in the file the Host named, if it named one, and says
/// whether it did. The file must not exist yet: a provider leaves one
/// diagnostic, and nothing it does not create is written through.
pub fn leave_provider_exit_diagnostic(
    diagnostic: &ProviderExitDiagnostic,
) -> std::io::Result<bool> {
    let Some(path) = std::env::var_os(HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV) else {
        return Ok(false);
    };
    write_new(std::path::Path::new(&path), diagnostic)?;
    Ok(true)
}

/// Creating the file exclusively also refuses a symbolic link in its place. On
/// Windows the Host's private folder passes its access list on to the file.
fn write_new(path: &std::path::Path, diagnostic: &ProviderExitDiagnostic) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    serde_json::to_writer(file, diagnostic).map_err(std::io::Error::from)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// A directory of its own under the system's temporary directory,
    /// removed with everything in it when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("hmux-provider-exit-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn diagnostic() -> ProviderExitDiagnostic {
        ProviderExitDiagnostic::from_stderr_tail(
            Some(0),
            None,
            "Claude's last line\n",
            false,
            str::to_owned,
        )
    }

    #[test]
    fn writes_one_private_diagnostic_the_host_can_read() {
        let scratch = Scratch::new("written");
        let path = scratch.0.join("provider-exit.json");
        write_new(&path, &diagnostic()).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let written: ProviderExitDiagnostic =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, diagnostic());
        assert!(write_new(&path, &diagnostic()).is_err());
    }

    #[test]
    fn never_writes_through_a_link_in_its_place() {
        let scratch = Scratch::new("linked");
        let target = scratch.0.join("target");
        let linked = scratch.0.join("linked.json");
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        assert!(write_new(&linked, &diagnostic()).is_err());
        assert!(!target.exists());
    }
}
