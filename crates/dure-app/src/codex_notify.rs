//! A person's own Codex `notify` chain, which a managed Codex launch keeps
//! running after its own reporter. The app and a backend without one read it
//! the same way when they publish Codex's managed terminal integration.

use std::path::{Path, PathBuf};

use crate::CODEX_NOTIFY_SCRIPT_FILE_V1;

/// The Codex config root a provider-default launch reads: the state
/// environment's own `CODEX_HOME` (`state_codex_home`), else an inherited one
/// the state environment does not remove, else `~/.codex`.
pub fn effective_codex_config_root_v1(
    state_codex_home: Option<&str>,
    state_removes_codex_home: bool,
    inherited_codex_home: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(root) = state_codex_home {
        return Ok(PathBuf::from(root));
    }
    if !state_removes_codex_home {
        if let Some(root) = inherited_codex_home.filter(|value| !value.as_os_str().is_empty()) {
            return Ok(root);
        }
    }
    home.filter(|value| !value.as_os_str().is_empty())
        .map(|home| home.join(".codex"))
        .ok_or_else(|| "managed_codex_notify_config_unavailable: HOME is not set".to_string())
}

/// Why a Codex config's `notify` chain can't be kept.
#[derive(Debug)]
pub enum CodexNotifyConfigErrorV1 {
    /// The config is there and can't be read.
    Unreadable(PathBuf, std::io::Error),
    /// The config is not TOML, or its `notify` is not a list of strings.
    Invalid(String),
}

impl std::fmt::Display for CodexNotifyConfigErrorV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(path, error) => write!(
                formatter,
                "managed_codex_notify_config_unavailable: read {}: {error}",
                path.display()
            ),
            Self::Invalid(why) => {
                write!(formatter, "managed_codex_notify_config_invalid: {why}")
            }
        }
    }
}

impl std::error::Error for CodexNotifyConfigErrorV1 {}

impl From<CodexNotifyConfigErrorV1> for String {
    fn from(error: CodexNotifyConfigErrorV1) -> Self {
        error.to_string()
    }
}

/// The `notify` argv of the Codex config in `config_root`, without the app's
/// managed notify hook; empty when there is no config or no `notify`.
pub fn codex_notify_chain_v1(config_root: &Path) -> Result<Vec<String>, CodexNotifyConfigErrorV1> {
    let path = config_root.join("config.toml");
    match std::fs::read_to_string(&path) {
        Ok(current) => notify_chain(&current, &path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        // Text that is not UTF-8 is no TOML either.
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => Err(
            CodexNotifyConfigErrorV1::Invalid(format!("read {}: {error}", path.display())),
        ),
        Err(error) => Err(CodexNotifyConfigErrorV1::Unreadable(path, error)),
    }
}

fn notify_chain(config: &str, path: &Path) -> Result<Vec<String>, CodexNotifyConfigErrorV1> {
    let invalid = || CodexNotifyConfigErrorV1::Invalid("notify must be a string array".to_string());
    let document: toml::Table = toml::from_str(config).map_err(|error| {
        CodexNotifyConfigErrorV1::Invalid(format!("parse {}: {error}", path.display()))
    })?;
    match document.get("notify") {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string).ok_or_else(invalid))
            .collect::<Result<Vec<_>, _>>()
            .map(|chain| {
                chain
                    .into_iter()
                    .filter(|entry| !entry.ends_with(CODEX_NOTIFY_SCRIPT_FILE_V1))
                    .collect()
            }),
        Some(_) => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_default_codex_config_ignores_a_poisoned_inherited_selector() {
        assert_eq!(
            effective_codex_config_root_v1(
                None,
                true,
                Some(PathBuf::from("/poisoned/codex-home")),
                Some(PathBuf::from("/canonical/home")),
            )
            .unwrap(),
            PathBuf::from("/canonical/home/.codex")
        );
        assert_eq!(
            effective_codex_config_root_v1(Some("/profile/codex"), true, None, None).unwrap(),
            PathBuf::from("/profile/codex")
        );
        assert!(effective_codex_config_root_v1(None, true, None, None).is_err());
    }

    #[test]
    fn the_notify_chain_keeps_the_persons_argv_and_drops_the_managed_hook() {
        let path = Path::new("/fixture/config.toml");
        assert_eq!(
            notify_chain("model = \"x\"\n", path).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            notify_chain(
                "notify = [\"/usr/local/bin/notify me\", \"--flag\", \"/x/managed-codex-notify.sh\"]\n",
                path,
            )
            .unwrap(),
            vec!["/usr/local/bin/notify me".to_string(), "--flag".to_string()]
        );
        assert!(
            notify_chain("notify = \"one string\"\n", path)
                .unwrap_err()
                .to_string()
                .starts_with("managed_codex_notify_config_invalid")
        );
        assert!(
            codex_notify_chain_v1(Path::new("/nonexistent/dure-fixture"))
                .unwrap()
                .is_empty()
        );
    }
}
