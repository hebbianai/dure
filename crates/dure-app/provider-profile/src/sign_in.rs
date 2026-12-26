//! The prepared account settings needed by a private Codex login.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::read_settings_file;

pub struct CodexFileSettings {
    pub config: Option<Vec<u8>>,
    pub inputs: BTreeSet<PathBuf>,
}

/// None means that Codex may keep the login elsewhere than in the account's
/// file: in the keyring, in either (auto reads the keyring first), or in a
/// store this version doesn't know. It then signs in directly in the account.
/// Use the prepared config, including settings inherited from the person's home.
pub fn codex_file_settings(account: &Path) -> io::Result<Option<CodexFileSettings>> {
    let config = read_settings_file(&account.join("config.toml"))
        .map_err(|_| io::ErrorKind::InvalidData)?
        .map(|(bytes, _)| bytes);
    let settings: toml::Table = toml::from_slice(config.as_deref().unwrap_or_default())
        .map_err(|_| io::ErrorKind::InvalidData)?;
    if settings
        .get("cli_auth_credentials_store")
        .is_some_and(|store| store.as_str() != Some("file"))
    {
        return Ok(None);
    }
    let mut inputs = BTreeSet::from([PathBuf::from(".env")]);
    for value in settings.values() {
        relative_paths(value, &mut inputs);
    }
    Ok(Some(CodexFileSettings { config, inputs }))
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
