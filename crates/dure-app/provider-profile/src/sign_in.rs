//! The prepared account settings needed by a private Codex login.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::read_settings_file;

mod store;
pub use store::sign_in_warning;

pub struct CodexFileSettings {
    pub config: Option<Vec<u8>>,
    pub inputs: BTreeSet<PathBuf>,
}

#[cfg(not(windows))]
const CODEX_SYSTEM_DIRECTORY: &str = "/etc/codex";

/// Only a file-only store makes a missing auth.json proof of sign-out.
pub fn codex_uses_file_store(account: &Path, system: &Path) -> bool {
    store::observed_store(account, system).is_ok_and(|store| store == "file")
}

/// The same system layers for staged sign-in and read-only observations.
pub fn codex_system_directory() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("DURE_TEST_CODEX_SYSTEM_DIR") {
        return dir.into();
    }
    #[cfg(windows)]
    return std::env::var_os("ProgramData")
        .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from)
        .join("OpenAI")
        .join("Codex");
    #[cfg(not(windows))]
    PathBuf::from(CODEX_SYSTEM_DIRECTORY)
}

/// Only file storage can safely change homes. Auto reads the keyring first,
/// even with a login file. Unknown stores stay in the original home too.
pub enum CodexSignIn {
    File(CodexFileSettings),
    Keyring,
    Auto,
    Other,
}

/// Use the prepared config, including settings inherited from the person's home.
pub fn codex_sign_in(account: &Path, system: &Path) -> io::Result<CodexSignIn> {
    let config = read_settings_file(&account.join("config.toml"))
        .map_err(|_| io::ErrorKind::InvalidData)?
        .map(|(bytes, _)| bytes);
    let settings: toml::Table = toml::from_slice(config.as_deref().unwrap_or_default())
        .map_err(|_| io::ErrorKind::InvalidData)?;
    match store::configured_store(&settings, system).as_deref() {
        Some("keyring") => return Ok(CodexSignIn::Keyring),
        Some("auto") => return Ok(CodexSignIn::Auto),
        Some("file") | None => {}
        Some(_) => return Ok(CodexSignIn::Other),
    }
    let mut inputs = BTreeSet::from([PathBuf::from(".env")]);
    for value in settings.values() {
        relative_paths(value, &mut inputs);
    }
    Ok(CodexSignIn::File(CodexFileSettings { config, inputs }))
}

/// Only consider paths within the home. The caller links individual files,
/// never a whole directory or a login.
fn relative_paths(value: &toml::Value, inputs: &mut BTreeSet<PathBuf>) {
    match value {
        toml::Value::Table(table) => {
            for value in table.values() {
                relative_paths(value, inputs);
            }
        }
        toml::Value::Array(array) => {
            for value in array {
                relative_paths(value, inputs);
            }
        }
        toml::Value::String(text) => {
            let path = Path::new(text);
            let path = path.strip_prefix(".").unwrap_or(path);
            if path.components().all(|c| matches!(c, Component::Normal(_))) {
                inputs.insert(path.to_owned());
            }
        }
        _ => {}
    }
}
