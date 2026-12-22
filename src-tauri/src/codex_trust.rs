//! Prepare Codex workspace trust before a managed process can consume its first prompt.
//!
//! A trust modal accepts PTY writes but consumes them as modal input, so transport receipts
//! cannot distinguish that state. This adapter removes the modal before launch, preserves the
//! user's existing config bytes, and never overrides an existing non-trusted choice.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CodexWorkspaceTrust {
    Added,
    AlreadyTrusted,
    ExistingUntrusted,
}

enum CodexTrustPlan {
    Current(CodexWorkspaceTrust),
    Append(String),
}

fn normalize_workspace_path(path: &Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err("codex workspace must be an absolute path".to_string());
    }
    let path = path
        .to_str()
        .ok_or_else(|| "codex workspace path is not valid Unicode".to_string())?;
    Ok(strip_windows_verbatim_prefix(path))
}

fn strip_windows_verbatim_prefix(path: &str) -> String {
    if let Some(path) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{path}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
}

fn toml_basic_string(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '\u{0008}' => quoted.push_str("\\b"),
            '\t' => quoted.push_str("\\t"),
            '\n' => quoted.push_str("\\n"),
            '\u{000C}' => quoted.push_str("\\f"),
            '\r' => quoted.push_str("\\r"),
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            character if character <= '\u{001F}' || character == '\u{007F}' => {
                quoted.push_str(&format!("\\u{:04X}", character as u32));
            }
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

fn project_header(path: &str) -> String {
    format!("[projects.{}]", toml_basic_string(path))
}

fn same_workspace_path(left: &str, right: &str) -> bool {
    let left = strip_windows_verbatim_prefix(left);
    let right = strip_windows_verbatim_prefix(right);
    let is_windows_path = |path: &str| {
        path.starts_with(r"\\")
            || (path.as_bytes().get(1) == Some(&b':')
                && path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic))
    };
    if is_windows_path(&left) && is_windows_path(&right) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}

fn existing_trust(config: &str, path: &str) -> Result<Option<CodexWorkspaceTrust>, String> {
    let parsed = toml::from_str::<toml::Value>(config)
        .map_err(|error| format!("parse Codex config.toml failed: {error}"))?;
    let Some(projects) = parsed.get("projects") else {
        return Ok(None);
    };
    let projects = projects
        .as_table()
        .ok_or_else(|| "Codex config.toml projects value must be a table".to_string())?;
    let Some(project) = projects
        .iter()
        .find_map(|(candidate, project)| same_workspace_path(candidate, path).then_some(project))
    else {
        return Ok(None);
    };
    if project.get("trust_level").and_then(toml::Value::as_str) == Some("trusted") {
        Ok(Some(CodexWorkspaceTrust::AlreadyTrusted))
    } else {
        Ok(Some(CodexWorkspaceTrust::ExistingUntrusted))
    }
}

fn trust_plan(config: &str, path: &str) -> Result<CodexTrustPlan, String> {
    if let Some(trust) = existing_trust(config, path)? {
        return Ok(CodexTrustPlan::Current(trust));
    }
    let mut next = String::with_capacity(config.len() + path.len() + 48);
    next.push_str(config);
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    if !next.is_empty() {
        next.push('\n');
    }
    next.push_str(&project_header(path));
    next.push_str("\ntrust_level = \"trusted\"\n");
    Ok(CodexTrustPlan::Append(next))
}

/// The config as it is now, with the permissions it has.
fn read_config(path: &Path) -> Result<Option<(String, std::fs::Permissions)>, String> {
    let failed = |error| format!("read Codex config.toml failed: {error}");
    match std::fs::read_to_string(path) {
        Ok(content) => {
            let metadata = std::fs::metadata(path).map_err(failed)?;
            Ok(Some((content, metadata.permissions())))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(error)),
    }
}

/// Only the user's own regular file under one name is replaced: a new file in
/// place of a link would leave the file it names behind.
fn require_replaceable(path: &Path) -> Result<(), String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("read Codex config.toml failed: {error}")),
    };
    #[cfg(unix)]
    let own = {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink() == 1 && metadata.uid() == unsafe { libc::geteuid() }
    };
    #[cfg(not(unix))]
    let own = true;
    if metadata.is_file() && own {
        Ok(())
    } else {
        Err("Codex config.toml is not the user's own regular file under one name".to_string())
    }
}

fn replace_config(
    path: &Path,
    content: &str,
    before: Option<&(String, std::fs::Permissions)>,
    before_publish: impl FnOnce(),
) -> Result<(), String> {
    require_replaceable(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "Codex config.toml has no parent directory".to_string())?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".config.toml.tmp-")
        .tempfile_in(parent)
        .map_err(|error| format!("create temporary Codex config failed: {error}"))?;
    temporary
        .write_all(content.as_bytes())
        .map_err(|error| format!("write Codex config.toml failed: {error}"))?;
    temporary
        .as_file_mut()
        .sync_all()
        .map_err(|error| format!("sync Codex config.toml failed: {error}"))?;
    // Windows keeps the replaced file's own attributes and access list.
    #[cfg(not(windows))]
    if let Some((_, permissions)) = before {
        temporary
            .as_file()
            .set_permissions(permissions.clone())
            .map_err(|error| format!("keep Codex config.toml's mode failed: {error}"))?;
    }
    before_publish();
    require_replaceable(path)?;
    if read_config(path)?.as_ref() != before {
        return Err("Codex config.toml changed meanwhile".to_string());
    }
    persist_config(temporary, path)
}

#[cfg(not(windows))]
fn persist_config(temporary: tempfile::NamedTempFile, path: &Path) -> Result<(), String> {
    temporary
        .persist(path)
        .map(|_| ())
        .map_err(|error| format!("replace Codex config.toml failed: {}", error.error))
}

#[cfg(windows)]
fn persist_config(temporary: tempfile::NamedTempFile, path: &Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, ReplaceFileW, MOVEFILE_WRITE_THROUGH, REPLACE_FILE_FLAGS,
    };

    let (file, source) = temporary
        .keep()
        .map_err(|error| format!("retain temporary Codex config failed: {}", error.error))?;
    drop(file);
    let source_wide = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let target_wide = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let replacement = unsafe {
        if path.exists() {
            ReplaceFileW(
                PCWSTR(target_wide.as_ptr()),
                PCWSTR(source_wide.as_ptr()),
                PCWSTR::null(),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        } else {
            MoveFileExW(
                PCWSTR(source_wide.as_ptr()),
                PCWSTR(target_wide.as_ptr()),
                MOVEFILE_WRITE_THROUGH,
            )
        }
    };
    if let Err(error) = replacement {
        let _ = std::fs::remove_file(&source);
        return Err(format!("replace Codex config.toml failed: {error}"));
    }
    Ok(())
}

fn ensure_workspace_trusted(home: &Path, workspace: &Path) -> Result<CodexWorkspaceTrust, String> {
    ensure_trusted_with_hook(home, workspace, || {})
}

fn ensure_trusted_with_hook(
    home: &Path,
    workspace: &Path,
    before_publish: impl FnOnce(),
) -> Result<CodexWorkspaceTrust, String> {
    let workspace = normalize_workspace_path(workspace)?;
    let config_dir = home.join(".codex");
    std::fs::create_dir_all(&config_dir)
        .map_err(|error| format!("create Codex config directory failed: {error}"))?;
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(config_dir.join("config.toml.hebbian.lock"))
        .map_err(|error| format!("open Codex config lock failed: {error}"))?;
    fs2::FileExt::lock_exclusive(&lock_file)
        .map_err(|error| format!("lock Codex config failed: {error}"))?;
    let path = config_dir.join("config.toml");
    let before = read_config(&path)?;
    let current = before.as_ref().map_or("", |(content, _)| content.as_str());
    match trust_plan(current, &workspace)? {
        CodexTrustPlan::Current(trust) => Ok(trust),
        CodexTrustPlan::Append(next) => {
            replace_config(&path, &next, before.as_ref(), before_publish)?;
            Ok(CodexWorkspaceTrust::Added)
        }
    }
}

/// The folder to trust when the person picked `folder`: that folder itself, or
/// the main folder of the repository it is a worktree of. Only the repository's
/// own record says so; what Git reports there follows files in the folder.
///
/// None for the home folder and those above it. Claude trusts what lies below a
/// trusted plain folder, so one pick would cover almost everything.
fn folder_to_trust(home: &Path, folder: &Path) -> Result<Option<PathBuf>, String> {
    let resolve = |path: &Path| {
        std::fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let folder = resolve(folder)?;
    let folder = dure_git_checkout::linked_worktree_repository(&folder)
        .map_or(Ok(folder), |repository| resolve(&repository))?;
    Ok((!resolve(home)?.starts_with(&folder)).then_some(folder))
}

/// What Codex's config says of the folder a managed start works in, on Windows.
/// Adding a location is what records a project; a start only passes that on to a
/// worktree the project's repository names back. None for any other folder:
/// nothing is recorded, and Codex asks for itself.
#[cfg(any(windows, test))]
pub(crate) fn trust_started_folder(
    home: &Path,
    folder: &Path,
) -> Result<Option<CodexWorkspaceTrust>, String> {
    let config = read_config(&home.join(".codex/config.toml"))?
        .map_or_else(String::new, |(content, _)| content);
    let recorded = |folder: &Path| existing_trust(&config, &normalize_workspace_path(folder)?);
    if let Some(trust) = recorded(folder)? {
        return Ok(Some(trust));
    }
    match folder_to_trust(home, folder)? {
        Some(project) if recorded(&project)? == Some(CodexWorkspaceTrust::AlreadyTrusted) => {
            ensure_workspace_trusted(home, folder).map(Some)
        }
        _ => Ok(None),
    }
}

/// Records a folder the person picked in the app as trusted by each provider.
/// One provider's failure does not keep the others from being written.
fn trust_picked_folder(home: &Path, dure_home: &Path, folder: &Path) -> Result<(), String> {
    let Some(folder) = folder_to_trust(home, folder)? else {
        return Ok(());
    };
    let codex = ensure_workspace_trusted(home, &folder).map(|_| ());
    #[cfg(not(windows))]
    let others = dure_provider_profile::trust_project(dure_home, home, &folder);
    // The other providers' records are only written on macOS and Linux.
    #[cfg(windows)]
    let others = {
        let _ = dure_home;
        Ok(())
    };
    codex.and(others)
}

#[tauri::command(async)]
pub fn trust_project_folder(path: String) -> Result<(), String> {
    let home = dirs::home_dir().ok_or_else(|| "home directory is unavailable".to_string())?;
    let (dure_home, _) = crate::app_home::app_root_resolution()?;
    trust_picked_folder(&home, &dure_home, Path::new(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXISTING: &str =
        "model = \"gpt-5.6\"\n\n[projects.\"/a/b\"]\ntrust_level = \"trusted\"\n";

    fn appended(config: &str, path: &str) -> String {
        match trust_plan(config, path).unwrap() {
            CodexTrustPlan::Append(next) => next,
            CodexTrustPlan::Current(trust) => {
                panic!("expected an append plan, found {trust:?}")
            }
        }
    }

    #[test]
    fn appends_a_missing_project_without_rewriting_existing_bytes() {
        let next = appended(EXISTING, "/c/d");
        assert!(next.starts_with(EXISTING));
        assert_eq!(
            existing_trust(&next, "/c/d").unwrap(),
            Some(CodexWorkspaceTrust::AlreadyTrusted)
        );
        assert_eq!(
            existing_trust(&next, "/a/b").unwrap(),
            Some(CodexWorkspaceTrust::AlreadyTrusted)
        );
    }

    #[test]
    fn preserves_an_existing_untrusted_choice() {
        let config = "[projects.\"/a/b\"]\ntrust_level = \"untrusted\"\n";
        assert_eq!(
            existing_trust(config, "/a/b").unwrap(),
            Some(CodexWorkspaceTrust::ExistingUntrusted)
        );
        assert!(matches!(
            trust_plan(config, "/a/b").unwrap(),
            CodexTrustPlan::Current(CodexWorkspaceTrust::ExistingUntrusted)
        ));
    }

    #[test]
    fn windows_project_identity_is_ascii_case_insensitive() {
        let config = "[projects.'C:\\Repo']\ntrust_level = 'untrusted'\n";
        assert_eq!(
            existing_trust(config, r"c:\repo").unwrap(),
            Some(CodexWorkspaceTrust::ExistingUntrusted)
        );
        assert!(matches!(
            trust_plan(config, r"c:\repo").unwrap(),
            CodexTrustPlan::Current(CodexWorkspaceTrust::ExistingUntrusted)
        ));
    }

    #[test]
    fn a_non_table_projects_value_is_not_overwritten() {
        assert!(existing_trust("projects = \"custom\"\n", "/a/b").is_err());
    }

    #[test]
    fn quotes_windows_and_unusual_paths_as_toml_keys() {
        let windows = r#"C:\Users\jwan\repo"with-quote"#;
        let next = appended("", windows);
        assert_eq!(
            existing_trust(&next, windows).unwrap(),
            Some(CodexWorkspaceTrust::AlreadyTrusted)
        );
        assert!(next.contains(r#"[projects."C:\\Users\\jwan\\repo\"with-quote"]"#));
    }

    #[test]
    fn append_preserves_comments_and_crlf_bytes() {
        let existing = "# keep this comment\r\nmodel = \"gpt-5.6\"\r\n";
        let next = appended(existing, "/c/d");
        assert!(next.as_bytes().starts_with(existing.as_bytes()));
    }

    #[test]
    fn removes_windows_verbatim_prefixes_without_changing_identity() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\work\repo"),
            r"C:\work\repo"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\repo"),
            r"\\server\share\repo"
        );
    }

    #[test]
    fn ensure_atomically_replaces_an_existing_config_once() {
        let temp = tempfile::tempdir().unwrap();
        let config_dir = temp.path().join(".codex");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("config.toml"), EXISTING).unwrap();
        let workspace = temp.path().join("workspace");
        assert_eq!(
            ensure_workspace_trusted(temp.path(), &workspace).unwrap(),
            CodexWorkspaceTrust::Added
        );
        let written = std::fs::read_to_string(config_dir.join("config.toml")).unwrap();
        assert!(written.starts_with(EXISTING));
        assert_eq!(
            ensure_workspace_trusted(temp.path(), &workspace).unwrap(),
            CodexWorkspaceTrust::AlreadyTrusted
        );
        assert_eq!(
            std::fs::read_to_string(config_dir.join("config.toml")).unwrap(),
            written
        );
        assert!(std::fs::read_dir(config_dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".config.toml.tmp-")));
    }

    #[test]
    fn a_config_that_changes_meanwhile_is_left_as_it_is() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join(".codex/config.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, EXISTING).unwrap();
        let theirs = "model = \"theirs\"\n";
        let refused = ensure_trusted_with_hook(temp.path(), &temp.path().join("workspace"), || {
            std::fs::write(&config, theirs).unwrap();
        });
        assert_eq!(
            refused,
            Err("Codex config.toml changed meanwhile".to_string())
        );
        assert_eq!(std::fs::read_to_string(&config).unwrap(), theirs);
    }

    #[cfg(unix)]
    #[test]
    fn a_config_keeps_its_mode_and_a_linked_one_is_left_as_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join(".codex/config.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, EXISTING).unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o640)).unwrap();
        ensure_workspace_trusted(temp.path(), &temp.path().join("one")).unwrap();
        let written = std::fs::read_to_string(&config).unwrap();
        let mode = std::fs::metadata(&config).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o640);

        let target = temp.path().join("dotfiles.toml");
        std::fs::rename(&config, &target).unwrap();
        std::os::unix::fs::symlink(&target, &config).unwrap();
        assert!(ensure_workspace_trusted(temp.path(), &temp.path().join("two")).is_err());
        assert!(config.is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), written);
        // Nothing to write, so nothing to refuse.
        assert_eq!(
            ensure_workspace_trusted(temp.path(), &temp.path().join("one")),
            Ok(CodexWorkspaceTrust::AlreadyTrusted)
        );
        std::fs::remove_file(&config).unwrap();
        std::fs::hard_link(&target, &config).unwrap();
        assert!(ensure_workspace_trusted(temp.path(), &temp.path().join("two")).is_err());
    }

    /// A home where all three providers have a record, and what each trusts.
    #[cfg(unix)]
    struct Homes {
        _root: tempfile::TempDir,
        home: PathBuf,
    }

    #[cfg(unix)]
    impl Homes {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().canonicalize().unwrap().join("home");
            for (file, content) in [
                (".codex/config.toml", ""),
                (".claude.json", "{}"),
                (".gemini/antigravity-cli/settings.json", "{}"),
            ] {
                let path = home.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, content).unwrap();
            }
            Self { _root: root, home }
        }

        fn folder(&self, name: &str) -> PathBuf {
            let folder = self.home.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        }

        fn git(&self, folder: &Path, arguments: &[&str]) {
            let mut command = std::process::Command::new("git");
            for (name, _) in std::env::vars_os() {
                if name.to_string_lossy().starts_with("GIT_") {
                    command.env_remove(name);
                }
            }
            let status = command
                .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
                .args(arguments)
                .current_dir(folder)
                .status()
                .unwrap();
            assert!(status.success(), "{arguments:?}");
        }

        fn repository(&self, name: &str) -> PathBuf {
            let folder = self.folder(name);
            self.git(&folder, &["init", "--quiet"]);
            self.git(
                &folder,
                &["commit", "--quiet", "--allow-empty", "-m", "one"],
            );
            folder
        }

        fn pick(&self, folder: &Path) {
            trust_picked_folder(&self.home, &self.home.join(".dure"), folder).unwrap();
        }

        /// The folders Codex, Claude and agy trust, in that order.
        fn trusted(&self) -> [Vec<PathBuf>; 3] {
            let read = |file: &str| std::fs::read_to_string(self.home.join(file)).unwrap();
            let codex: toml::Table = toml::from_str(&read(".codex/config.toml")).unwrap();
            let claude: serde_json::Value = serde_json::from_str(&read(".claude.json")).unwrap();
            let agy: serde_json::Value =
                serde_json::from_str(&read(".gemini/antigravity-cli/settings.json")).unwrap();
            [
                codex.get("projects").map_or(Vec::new(), |projects| {
                    projects
                        .as_table()
                        .unwrap()
                        .keys()
                        .map(PathBuf::from)
                        .collect()
                }),
                claude["projects"]
                    .as_object()
                    .map_or(Vec::new(), |projects| {
                        projects.keys().map(PathBuf::from).collect()
                    }),
                agy["trustedWorkspaces"]
                    .as_array()
                    .map_or(Vec::new(), |folders| {
                        folders
                            .iter()
                            .map(|one| one.as_str().unwrap().into())
                            .collect()
                    }),
            ]
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_picked_folder_is_trusted_by_every_provider_and_a_worktree_as_its_project() {
        let homes = Homes::new();
        let project = homes.repository("code/project");
        homes.git(
            &project,
            &["worktree", "add", "--quiet", "-b", "side", "../side"],
        );
        homes.pick(&project.with_file_name("side"));
        assert_eq!(homes.trusted(), [(); 3].map(|()| vec![project.clone()]));
        let inside = homes.folder("code/project/package");
        homes.pick(&inside);
        let [codex, claude, agy] = homes.trusted();
        assert_eq!(
            claude,
            std::slice::from_ref(&project),
            "Claude opens it without asking"
        );
        for trusted in [codex, agy] {
            assert_eq!(trusted, [project.clone(), inside.clone()]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_picked_folder_whose_git_files_name_another_repository_gives_that_one_nothing() {
        let homes = Homes::new();
        let other = homes.repository("code/other");
        homes.git(
            &other,
            &["worktree", "add", "--quiet", "-b", "real", "../real"],
        );
        let git = other.join(".git");
        let mut picked = Vec::new();
        for (name, pointer) in [
            ("repository", git.display().to_string()),
            ("record", git.join("worktrees/real").display().to_string()),
            ("common", "meta".to_string()),
        ] {
            let folder = homes.folder(&format!("downloads/{name}"));
            std::fs::write(folder.join(".git"), format!("gitdir: {pointer}\n")).unwrap();
            picked.push(folder);
        }
        let meta = homes.folder("downloads/common/meta");
        std::fs::write(meta.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(meta.join("commondir"), format!("{}\n", git.display())).unwrap();
        std::fs::write(
            meta.join("gitdir"),
            format!("{}\n", picked[2].join(".git").display()),
        )
        .unwrap();
        for folder in &picked {
            homes.pick(folder);
        }
        picked.sort();
        for mut trusted in homes.trusted() {
            trusted.sort();
            assert_eq!(trusted, picked, "only what was picked");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_start_records_only_a_worktree_of_a_project_that_was_added() {
        let homes = Homes::new();
        let start = |folder: &Path| trust_started_folder(&homes.home, folder).unwrap();
        let project = homes.repository("code/project");
        homes.git(
            &project,
            &["worktree", "add", "--quiet", "-b", "side", "../side"],
        );
        let side = project.with_file_name("side");
        let planted = homes.folder("downloads/planted");
        std::fs::copy(side.join(".git"), planted.join(".git")).unwrap();
        for folder in [&project, &side, &planted, &homes.home] {
            assert_eq!(start(folder), None, "nobody added the project");
        }
        assert_eq!(homes.trusted()[0], Vec::<PathBuf>::new());

        homes.pick(&project);
        assert_eq!(start(&project), Some(CodexWorkspaceTrust::AlreadyTrusted));
        assert_eq!(start(&side), Some(CodexWorkspaceTrust::Added));
        for folder in [&planted, &homes.repository("code/other")] {
            assert_eq!(start(folder), None);
        }
        assert_eq!(homes.trusted()[0], [project.clone(), side]);

        let config = homes.home.join(".codex/config.toml");
        let refused = project_header(project.to_str().unwrap()) + "\ntrust_level = \"untrusted\"\n";
        std::fs::write(&config, &refused).unwrap();
        assert_eq!(
            start(&project),
            Some(CodexWorkspaceTrust::ExistingUntrusted)
        );
        assert_eq!(start(&project.with_file_name("side")), None);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), refused);
    }

    #[cfg(unix)]
    #[test]
    fn the_home_folder_and_those_above_it_are_not_trusted() {
        let homes = Homes::new();
        let empty = homes.trusted();
        for folder in homes.home.ancestors() {
            homes.pick(folder);
        }
        assert_eq!(homes.trusted(), empty);
    }

    #[test]
    fn absolute_path_is_the_only_identity_requirement() {
        let temp = tempfile::tempdir().unwrap();
        assert!(ensure_workspace_trusted(temp.path(), Path::new("relative/path")).is_err());
        assert!(!temp.path().join(".codex").exists());

        let unusual = temp.path().join(PathBuf::from("project-with\nnewline"));
        assert_eq!(
            ensure_workspace_trusted(temp.path(), &unusual).unwrap(),
            CodexWorkspaceTrust::Added
        );
    }
}
