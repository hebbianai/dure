//! The prepared account settings needed by a private Codex login.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::read_settings_file;

pub struct CodexFileSettings {
    pub config: Option<Vec<u8>>,
    pub force_file: bool,
    pub inputs: BTreeSet<PathBuf>,
}

/// None means that the provider must address the account's own keyring entry.
/// Use the prepared config, including settings inherited from the person's home.
pub fn codex_file_settings(
    account: &Path,
    has_login: bool,
) -> io::Result<Option<CodexFileSettings>> {
    let config = read_settings_file(&account.join("config.toml"))
        .map_err(|_| io::ErrorKind::InvalidData)?
        .map(|(bytes, _)| bytes);
    let settings: toml::Table = toml::from_slice(config.as_deref().unwrap_or_default())
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let store = settings
        .get("cli_auth_credentials_store")
        .map_or(Some("file"), toml::Value::as_str);
    let force_file = match store {
        Some("file") => false,
        Some("auto") if has_login => true,
        Some("auto" | "keyring") => return Ok(None),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let mut inputs = BTreeSet::from([PathBuf::from(".env")]);
    for value in settings.values() {
        relative_paths(value, &mut inputs);
    }
    Ok(Some(CodexFileSettings {
        config,
        force_file,
        inputs,
    }))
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
