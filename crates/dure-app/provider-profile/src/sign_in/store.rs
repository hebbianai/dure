//! File layers for Codex login (codex-rs/config/src/loader, 0.180.0).
//! A required store overrides every config value (core/src/config/mod.rs).
//! Dure does not read macOS managed preferences or Codex's cloud-managed settings.

use std::fs::OpenOptions;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const STORE: &str = "cli_auth_credentials_store";

// Unlike staged account settings, system settings and read-only hints
// may follow a config link. Never block on a pipe or stage these inputs.
fn read_config(path: &Path) -> io::Result<toml::Table> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    toml::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn system_store(path: &Path) -> Option<String> {
    Some(read_config(path).ok()?.get(STORE)?.as_str()?.to_owned())
}

/// Observations can follow a config link. Sign-in still requires trusted
/// account settings. A broken account config proves nothing.
pub(super) fn observed_store(account: &Path, system: &Path) -> io::Result<String> {
    let settings = match read_config(&account.join("config.toml")) {
        Ok(settings) => settings,
        Err(error) if error.kind() == io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(error),
    };
    Ok(configured_store(&settings, system).unwrap_or_else(|| "file".into()))
}

pub fn sign_in_warning(account: &Path, system: &Path) -> Option<&'static str> {
    if !account.is_dir() {
        return None;
    }
    match observed_store(account, system).ok()?.as_str() {
        "keyring" => Some("keyring"),
        "auto" => Some("auto"),
        _ => None,
    }
}

pub fn configured_store(settings: &toml::Table, system: &Path) -> Option<String> {
    if let Some(required) = system_store(&system.join("requirements.toml")) {
        return Some(required);
    }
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
