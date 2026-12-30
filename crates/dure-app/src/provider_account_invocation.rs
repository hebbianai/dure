//! How a Dure account reaches a provider whose CLI takes its state folder
//! only as a flag (#1925).
//!
//! Antigravity's `agy` keeps one keychain login for every folder, and reads
//! no variable for its folder. A Dure account is therefore a folder that a
//! launch names in `DURE_ANTIGRAVITY_CONFIG_DIR`, the variable its credential
//! environment policy selects. Every agy process Dure starts on that account
//! — the managed launcher, the sign-in, its status and its sign-out — reads
//! this one row: the flag that moves agy onto the account's folder, and the
//! variable that keeps the account's login in files there instead of the
//! keychain. A launch that skipped it would run on the person's own login,
//! so the launch paths refuse an account launch that this row does not reach.
//!
//! The login files stay owner-only: a sign-in leaves them `0600` in `0700`
//! folders, and a launch refuses an account whose login another user could
//! read, rather than quietly fixing it. Nothing here names those files in a
//! message.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::shell_words::quote;

/// One provider's account invocation, as a row of data.
#[derive(Debug)]
pub struct ProviderAccountInvocationV1 {
    provider: &'static str,
    /// The launch variable naming the account folder: the provider's one
    /// credential state root.
    state_variable: &'static str,
    /// The provider's flag for its state folder, and that folder inside the
    /// account folder.
    folder_flag: &'static str,
    folder: &'static str,
    /// What the provider must also see for the account's login to stay in
    /// its folder.
    environment: &'static [(&'static str, &'static str)],
    /// Where in the provider's folder its login files are, by name prefix, and
    /// the exact file names that must all be present for a login to be usable.
    login_directory: &'static str,
    login_file_prefix: &'static str,
    required_login_files: &'static [&'static str],
    sign_in: &'static [&'static str],
    sign_out: &'static [&'static str],
    /// Exits 0 when the folder holds a login, 1 when it does not.
    status: &'static [&'static str],
    /// Prints the account's quota usage as one JSON document.
    usage: &'static [&'static str],
}

/// agy (1.5.30): `--gemini_dir` moves all of its state, and with
/// `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` its login is
/// `antigravity-cli/antigravity-oauth-token*` there. Its sign-in without a
/// browser prints Google's page and reads the code that page's callback
/// shows, so it also signs in on a host without a display.
pub const ANTIGRAVITY_ACCOUNT_INVOCATION_V1: ProviderAccountInvocationV1 =
    ProviderAccountInvocationV1 {
        provider: "antigravity",
        state_variable: "DURE_ANTIGRAVITY_CONFIG_DIR",
        folder_flag: "--gemini_dir",
        folder: ".gemini",
        environment: &[("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")],
        login_directory: "antigravity-cli",
        login_file_prefix: "antigravity-oauth-token",
        required_login_files: &[
            "antigravity-oauth-token-unified",
            "antigravity-oauth-token-unified-session",
        ],
        sign_in: &["login", "--no-browser"],
        sign_out: &["logout"],
        status: &["login", "--status"],
        usage: &["usage", "--json"],
    };

const INVOCATIONS: &[ProviderAccountInvocationV1] = &[ANTIGRAVITY_ACCOUNT_INVOCATION_V1];

/// The account invocation of `provider`, when its accounts need one.
#[must_use]
pub fn provider_account_invocation_v1(
    provider: &str,
) -> Option<&'static ProviderAccountInvocationV1> {
    INVOCATIONS
        .iter()
        .find(|invocation| invocation.provider == provider)
}

/// The providers whose accounts report their quota usage with the
/// invocation's usage command, which reads a quota per group of the
/// provider's models (agy's `usage --json`) rather than one over the login.
pub fn quota_group_providers_v1() -> impl Iterator<Item = &'static str> {
    INVOCATIONS
        .iter()
        .filter(|invocation| !invocation.usage.is_empty())
        .map(|invocation| invocation.provider)
}

/// Why an account's login may not start the provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderAccountLoginRefusalV1 {
    /// Another user of the computer could read it.
    Exposed,
    /// It is a link, not a file of the account's owner.
    Untrusted,
    /// It could not be inspected.
    Unreadable,
}

impl ProviderAccountLoginRefusalV1 {
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Exposed => "provider_account_login_exposed",
            Self::Untrusted => "provider_account_login_untrusted",
            Self::Unreadable => "provider_account_login_unreadable",
        }
    }

    /// What the person reads; it never names the login's files.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::Exposed => {
                "This account's sign-in can be read by other users of this computer, so Dure won't start the provider with it. Sign the account in again in Dure, or remove it."
            }
            Self::Untrusted => {
                "This account's sign-in is not a private file of this user, so Dure won't start the provider with it. Remove the account in Dure and add it again."
            }
            Self::Unreadable => "Dure could not check that this account's sign-in is private.",
        }
    }
}

impl ProviderAccountInvocationV1 {
    #[must_use]
    pub fn provider(&self) -> &'static str {
        self.provider
    }

    #[must_use]
    pub fn state_variable(&self) -> &'static str {
        self.state_variable
    }

    /// The provider's own state folder inside `account`.
    #[must_use]
    pub fn provider_folder(&self, account: &Path) -> PathBuf {
        account.join(self.folder)
    }

    /// The arguments that follow the executable for a process on `account`,
    /// each its own argument.
    #[must_use]
    pub fn arguments(&self, account: &Path) -> [OsString; 2] {
        [
            self.folder_flag.into(),
            self.provider_folder(account).into_os_string(),
        ]
    }

    #[must_use]
    pub fn environment(&self) -> &'static [(&'static str, &'static str)] {
        self.environment
    }

    #[must_use]
    pub const fn sign_in_arguments(&self) -> &'static [&'static str] {
        self.sign_in
    }

    #[must_use]
    pub const fn sign_out_arguments(&self) -> &'static [&'static str] {
        self.sign_out
    }

    #[must_use]
    pub const fn status_arguments(&self) -> &'static [&'static str] {
        self.status
    }

    #[must_use]
    pub const fn usage_arguments(&self) -> &'static [&'static str] {
        self.usage
    }

    /// The account folder a launch environment selects, if any.
    #[must_use]
    pub fn selected_account<'a>(
        &self,
        values: &'a std::collections::BTreeMap<String, String>,
    ) -> Option<&'a Path> {
        values
            .get(self.state_variable)
            .filter(|value| !value.is_empty())
            .map(Path::new)
    }

    /// The managed launcher's lines that move a launch onto the account its
    /// environment selects: the provider (`$1`) gets the folder flag first,
    /// and the launch the variables. `provider_folder` names the folder for
    /// the lines after these; it stays unset on the person's own login.
    #[must_use]
    pub fn launcher_lines(&self) -> String {
        let variable = self.state_variable;
        let mut lines = format!(
            "unset provider_folder\nif [ -n \"${{{variable}:-}}\" ]; then\n  provider_folder=\"${variable}\"/{folder}\n  provider=$1\n  shift\n  set -- \"$provider\" {flag} \"$provider_folder\" \"$@\"\n",
            folder = quote(self.folder),
            flag = quote(self.folder_flag),
        );
        for (name, value) in self.environment {
            lines.push_str(&format!("  {name}={}\n  export {name}\n", quote(value)));
        }
        lines.push_str("fi\n");
        lines
    }

    /// Whether `account` holds a login, judged by its files' names alone:
    /// nothing is read. When the provider requires a fixed set of login files
    /// (such as agy's unified token and unified-session pair, #2645), every
    /// required file must be present.
    pub fn holds_login(&self, account: &Path) -> std::io::Result<bool> {
        Ok(self.has_login_files(&self.login_files(account)?))
    }

    /// Check the same snapshot when a caller also needs the files' metadata.
    pub fn has_login_files(&self, files: &[PathBuf]) -> bool {
        !files.is_empty()
            && self.required_login_files.iter().all(|required| {
                files
                    .iter()
                    .any(|path| path.file_name().and_then(|name| name.to_str()) == Some(*required))
            })
    }

    /// The login files the provider has written in `account`, sorted. Only
    /// their names and metadata may be used: their contents are the login.
    pub fn login_files(&self, account: &Path) -> std::io::Result<Vec<PathBuf>> {
        let directory = self.provider_folder(account).join(self.login_directory);
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut files = Vec::new();
        for entry in entries {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(self.login_file_prefix))
            {
                files.push(entry.path());
            }
        }
        files.sort();
        Ok(files)
    }

    /// The folders of `account` its login files are in.
    #[must_use]
    pub fn login_directories(&self, account: &Path) -> [PathBuf; 2] {
        let folder = self.provider_folder(account);
        let login = folder.join(self.login_directory);
        [folder, login]
    }
}

#[cfg(unix)]
impl ProviderAccountInvocationV1 {
    /// Leaves the login a sign-in wrote in `account` owner-only: its folders
    /// `0700` and its files `0600`. A link among them is refused.
    pub fn secure_login(&self, account: &Path) -> Result<(), ProviderAccountLoginRefusalV1> {
        use std::os::unix::fs::PermissionsExt;
        let owner = owner_of(account)?;
        for directory in self.login_directories(account) {
            match std::fs::symlink_metadata(&directory) {
                Ok(metadata) => {
                    require_owned(&metadata, owner, true)?;
                    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
                        .map_err(|_| ProviderAccountLoginRefusalV1::Unreadable)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) => return Err(ProviderAccountLoginRefusalV1::Unreadable),
            }
        }
        for file in self
            .login_files(account)
            .map_err(|_| ProviderAccountLoginRefusalV1::Unreadable)?
        {
            let metadata = std::fs::symlink_metadata(&file)
                .map_err(|_| ProviderAccountLoginRefusalV1::Unreadable)?;
            require_owned(&metadata, owner, false)?;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
                .map_err(|_| ProviderAccountLoginRefusalV1::Unreadable)?;
        }
        Ok(())
    }

    /// Refuses `account` when another user could read its login, or a login
    /// file is not a private file of the account's owner. An account without
    /// a login passes: the provider then asks to sign in.
    pub fn require_private_login(
        &self,
        account: &Path,
    ) -> Result<(), ProviderAccountLoginRefusalV1> {
        use std::os::unix::fs::PermissionsExt;
        let owner = owner_of(account)?;
        for directory in self.login_directories(account) {
            match std::fs::symlink_metadata(&directory) {
                Ok(metadata) => require_owned(&metadata, owner, true)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) => return Err(ProviderAccountLoginRefusalV1::Unreadable),
            }
        }
        for file in self
            .login_files(account)
            .map_err(|_| ProviderAccountLoginRefusalV1::Unreadable)?
        {
            let metadata = std::fs::symlink_metadata(&file)
                .map_err(|_| ProviderAccountLoginRefusalV1::Unreadable)?;
            require_owned(&metadata, owner, false)?;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(ProviderAccountLoginRefusalV1::Exposed);
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn owner_of(account: &Path) -> Result<u32, ProviderAccountLoginRefusalV1> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(account)
        .map(|metadata| metadata.uid())
        .map_err(|_| ProviderAccountLoginRefusalV1::Unreadable)
}

#[cfg(unix)]
fn require_owned(
    metadata: &std::fs::Metadata,
    owner: u32,
    directory: bool,
) -> Result<(), ProviderAccountLoginRefusalV1> {
    use std::os::unix::fs::MetadataExt;
    let kind = metadata.file_type();
    let expected = if directory {
        kind.is_dir()
    } else {
        kind.is_file()
    };
    if !expected || metadata.uid() != owner {
        return Err(ProviderAccountLoginRefusalV1::Untrusted);
    }
    Ok(())
}

/// An owner-only folder a test removes when it ends.
#[cfg(all(test, unix))]
pub(crate) struct ScratchDir(PathBuf);

#[cfg(all(test, unix))]
impl ScratchDir {
    pub(crate) fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "dure-app-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(all(test, unix))]
impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn antigravity() -> &'static ProviderAccountInvocationV1 {
        provider_account_invocation_v1("antigravity").unwrap()
    }

    fn signed_in(mode: u32) -> ScratchDir {
        let account = ScratchDir::new();
        let login = account.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&login).unwrap();
        for name in [
            "antigravity-oauth-token-unified",
            "antigravity-oauth-token-unified-session",
        ] {
            let file = login.join(name);
            std::fs::write(&file, b"token").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        std::fs::write(login.join("settings.json"), b"{}").unwrap();
        std::fs::set_permissions(
            login.join("settings.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        account
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn only_antigravity_has_an_account_invocation() {
        assert!(provider_account_invocation_v1("antigravity").is_some());
        for provider in ["claude", "codex", "kimi", "gemini", ""] {
            assert!(provider_account_invocation_v1(provider).is_none());
        }
        assert_eq!(
            quota_group_providers_v1().collect::<Vec<_>>(),
            ["antigravity"]
        );
    }

    #[test]
    fn its_state_variable_is_one_the_credential_policy_selects() {
        for invocation in INVOCATIONS {
            let policy = crate::provider_credential_environment_policy_v1(invocation.provider)
                .expect("an account invocation needs a credential environment policy");
            assert_eq!(policy.state_roots(), [invocation.state_variable]);
        }
    }

    #[test]
    fn the_folder_is_one_argument_after_the_flag() {
        let account = Path::new("/home/a b/.dure/accounts/antigravity-work");
        assert_eq!(
            antigravity().arguments(account),
            [
                OsString::from("--gemini_dir"),
                OsString::from("/home/a b/.dure/accounts/antigravity-work/.gemini")
            ]
        );
    }

    #[test]
    fn a_launch_selects_the_account_its_environment_names() {
        let mut values = BTreeMap::new();
        assert_eq!(antigravity().selected_account(&values), None);
        values.insert("DURE_ANTIGRAVITY_CONFIG_DIR".to_string(), String::new());
        assert_eq!(antigravity().selected_account(&values), None);
        values.insert("DURE_ANTIGRAVITY_CONFIG_DIR".to_string(), "/a".to_string());
        assert_eq!(
            antigravity().selected_account(&values),
            Some(Path::new("/a"))
        );
    }

    #[test]
    fn the_launcher_moves_only_an_account_launch() {
        let script = format!(
            "set -u\n{}printf '%s|' \"$@\" \"${{AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-unset}}\" \"${{provider_folder:-none}}\"\n",
            antigravity().launcher_lines()
        );
        let run = |account: Option<&str>| {
            let mut command = std::process::Command::new("/bin/sh");
            command
                .args(["-c", &script, "sh", "agy", "--model", "x y"])
                .env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
                .env_remove("DURE_ANTIGRAVITY_CONFIG_DIR")
                // A folder the launch inherits never redirects anything.
                .env("provider_folder", "/inherited");
            if let Some(account) = account {
                command.env("DURE_ANTIGRAVITY_CONFIG_DIR", account);
            }
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        };
        assert_eq!(run(None), "agy|--model|x y|unset|none|");
        assert_eq!(
            run(Some("/acc ounts/antigravity-w")),
            "agy|--gemini_dir|/acc ounts/antigravity-w/.gemini|--model|x y|1|/acc ounts/antigravity-w/.gemini|"
        );
    }

    #[test]
    fn a_sign_in_leaves_the_login_owner_only() {
        let account = signed_in(0o644);
        std::fs::set_permissions(
            account.path().join(".gemini"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        antigravity().secure_login(account.path()).unwrap();
        let login = account.path().join(".gemini/antigravity-cli");
        assert_eq!(mode(&account.path().join(".gemini")), 0o700);
        assert_eq!(mode(&login), 0o700);
        assert_eq!(mode(&login.join("antigravity-oauth-token-unified")), 0o600);
        assert_eq!(
            mode(&login.join("antigravity-oauth-token-unified-session")),
            0o600
        );
        assert_eq!(mode(&login.join("settings.json")), 0o644);
        antigravity().require_private_login(account.path()).unwrap();
    }

    #[test]
    fn a_launch_refuses_a_login_others_can_read_and_leaves_it_as_it_is() {
        let account = signed_in(0o600);
        antigravity().require_private_login(account.path()).unwrap();
        for wider in [0o640, 0o604, 0o660] {
            let file = account
                .path()
                .join(".gemini/antigravity-cli/antigravity-oauth-token-unified");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(wider)).unwrap();
            assert_eq!(
                antigravity().require_private_login(account.path()),
                Err(ProviderAccountLoginRefusalV1::Exposed)
            );
            assert_eq!(mode(&file), wider);
        }
    }

    #[test]
    fn a_linked_login_is_refused() {
        let account = signed_in(0o600);
        let login = account.path().join(".gemini/antigravity-cli");
        let elsewhere = account.path().join("elsewhere");
        std::fs::write(&elsewhere, b"token").unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, login.join("antigravity-oauth-token")).unwrap();
        assert_eq!(
            antigravity().require_private_login(account.path()),
            Err(ProviderAccountLoginRefusalV1::Untrusted)
        );
        assert_eq!(
            antigravity().secure_login(account.path()),
            Err(ProviderAccountLoginRefusalV1::Untrusted)
        );
        // So is a login folder that is a link elsewhere.
        let linked = ScratchDir::new();
        let elsewhere = ScratchDir::new();
        std::os::unix::fs::symlink(elsewhere.path(), linked.path().join(".gemini")).unwrap();
        assert_eq!(
            antigravity().require_private_login(linked.path()),
            Err(ProviderAccountLoginRefusalV1::Untrusted)
        );
    }

    #[test]
    fn an_account_holds_a_login_when_its_login_files_are_there() {
        assert!(antigravity().holds_login(signed_in(0o600).path()).unwrap());
        // Missing either half of agy's unified login pair reads as signed out (#2645).
        for missing in [
            "antigravity-oauth-token-unified-session",
            "antigravity-oauth-token-unified",
        ] {
            let partial = signed_in(0o600);
            std::fs::remove_file(partial.path().join(".gemini/antigravity-cli").join(missing))
                .unwrap();
            assert!(
                !antigravity().holds_login(partial.path()).unwrap(),
                "missing {missing}"
            );
        }
        let empty = ScratchDir::new();
        assert!(!antigravity().holds_login(empty.path()).unwrap());
        std::fs::create_dir_all(empty.path().join(".gemini/antigravity-cli")).unwrap();
        std::fs::write(
            empty.path().join(".gemini/antigravity-cli/settings.json"),
            b"{}",
        )
        .unwrap();
        assert!(!antigravity().holds_login(empty.path()).unwrap());
    }

    #[test]
    fn an_account_without_a_login_passes_and_secures_nothing() {
        let account = ScratchDir::new();
        antigravity().require_private_login(account.path()).unwrap();
        antigravity().secure_login(account.path()).unwrap();
        assert!(!account.path().join(".gemini").exists());
    }

    #[test]
    fn refusals_never_name_the_login_files() {
        for refusal in [
            ProviderAccountLoginRefusalV1::Exposed,
            ProviderAccountLoginRefusalV1::Untrusted,
            ProviderAccountLoginRefusalV1::Unreadable,
        ] {
            assert!(!refusal.message().contains("token"));
            assert!(!refusal.message().contains(".gemini"));
        }
    }
}
