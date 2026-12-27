//! File layers for Codex login (codex-rs/config/src/loader, 0.180.0).
//! Legacy managed settings on Unix override the account. System defaults
//! apply only when neither has selected a store.

use std::fs::OpenOptions;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const STORE: &str = "cli_auth_credentials_store";

/// System settings can be owned by root. Take only the store from a
/// readable regular file, never its contents or inputs for the private home.
fn system_store(path: &Path) -> Option<String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let mut file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let settings: toml::Table = toml::from_slice(&bytes).ok()?;
    Some(settings.get(STORE)?.as_str()?.to_owned())
}

pub fn configured_store(settings: &toml::Table, system: &Path) -> Option<String> {
    let managed = if cfg!(unix) {
        system_store(&system.join("managed_config.toml"))
    } else {
        None
    };
    managed
        .or_else(|| {
            settings
                .get(STORE)
                .map(|v| v.as_str().unwrap_or_default().to_owned())
        })
        .or_else(|| system_store(&system.join("config.toml")))
}
