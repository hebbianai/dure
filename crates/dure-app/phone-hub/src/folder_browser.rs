//! OS adapter exposing local hub directories to a paired phone.
//!
//! A phone browses, creates and launches in folders inside one home, which
//! the hub's host names (`HubServices::browsing_folders_in`): a hub that was
//! given none opens no folder.

use crate::permission::{self, PhonePermission};
use dure_hub_protocol::folder_browser::{FolderEntry, HubFolderBrowserResult};
use dure_private_files::check_file_name;
use hebbian_bounded_process::launch_umask;
use std::fs::DirEntry;
use std::path::{Component, Path, PathBuf, Prefix};

const NO_HOME: &str = "Could not find the home directory";
const OUTSIDE: &str = "Only folders inside the home directory can be opened";

pub fn browse(home: Option<&Path>, path: Option<&str>) -> HubFolderBrowserResult {
    let Some(home) = home else {
        return HubFolderBrowserResult::refused(NO_HOME, "folder_unavailable");
    };
    match open_directory(home, path.map_or_else(|| home.to_path_buf(), PathBuf::from)) {
        Ok((path, entries)) => HubFolderBrowserResult::opened(path, entries),
        Err(detail) => HubFolderBrowserResult::refused(detail, "folder_unavailable"),
    }
}

pub fn create(
    home: Option<&Path>,
    parent: &str,
    name: &str,
    permission: &PhonePermission,
) -> HubFolderBrowserResult {
    let Some(home) = home else {
        return HubFolderBrowserResult::refused(NO_HOME, "folder_unavailable");
    };
    create_inside(home, parent, name, permission)
}

/// Resolve one phone-supplied launch folder inside this account's home.
pub fn resolve(home: Option<&Path>, path: &str) -> Result<String, String> {
    let home = home.ok_or_else(|| NO_HOME.to_string())?;
    resolve_inside(home, path).map(|path| shown(&path))
}

fn create_inside(
    home: &Path,
    parent: &str,
    name: &str,
    permission: &PhonePermission,
) -> HubFolderBrowserResult {
    let Some(name) = folder_name(name) else {
        return HubFolderBrowserResult::refused(
            "This name can't be used for a folder. Choose another one.",
            "invalid_folder_name",
        );
    };
    let given = home;
    let home = match std::fs::canonicalize(home) {
        Ok(home) => home,
        Err(error) => {
            return HubFolderBrowserResult::refused(error.to_string(), "folder_unavailable");
        }
    };
    let outside = || {
        HubFolderBrowserResult::refused(
            "Folders can only be created inside the home directory",
            "folder_unavailable",
        )
    };
    if !may_be_inside([given, &home], Path::new(parent)) {
        return outside();
    }
    let parent = match std::fs::canonicalize(parent) {
        Ok(parent) if !is_inside(&home, &parent) => return outside(),
        Ok(parent) if parent.is_dir() => parent,
        Ok(_) => {
            return HubFolderBrowserResult::refused(
                "The parent path is not a folder",
                "folder_unavailable",
            );
        }
        Err(error) => {
            return HubFolderBrowserResult::refused(error.to_string(), "folder_unavailable");
        }
    };
    let target = parent.join(name);
    if permission.to_write().is_err() {
        return HubFolderBrowserResult::refused(permission::ENDED, "folder_create_failed");
    }
    match launch_umask::create_dir(&target) {
        Ok(()) => {}
        // A retry after response loss stays idempotent: an existing directory
        // with the requested name is already the requested result.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && target.is_dir() => {}
        Err(error) => {
            return HubFolderBrowserResult::refused(error.to_string(), "folder_create_failed");
        }
    }
    match open_directory(&home, target) {
        Ok((path, entries)) => HubFolderBrowserResult::opened(path, entries),
        Err(detail) => HubFolderBrowserResult::refused(detail, "folder_unavailable"),
    }
}

fn folder_name(name: &str) -> Option<&str> {
    let trimmed = name.trim();
    let mut components = Path::new(trimmed).components();
    match (components.next(), components.next()) {
        // Windows reads some names as another one, or as a device.
        (Some(Component::Normal(_)), None) if cfg!(windows) => {
            check_file_name(trimmed).is_ok().then_some(trimmed)
        }
        (Some(Component::Normal(_)), None) if !trimmed.is_empty() => Some(trimmed),
        _ => None,
    }
}

/// Whether `path` can be inside the home, which is at `homes` by its given and
/// by its real path, before the disk is asked: on Windows a path can name another
/// computer, which would be contacted to look for it.
fn may_be_inside(homes: [&Path; 2], path: &Path) -> bool {
    let drive = |path: &Path| match path.components().next() {
        Some(Component::Prefix(drive)) => match drive.kind() {
            Prefix::Disk(name) | Prefix::VerbatimDisk(name) => Some([name].to_ascii_lowercase()),
            Prefix::UNC(computer, share) | Prefix::VerbatimUNC(computer, share) => {
                let names = [computer.as_encoded_bytes(), share.as_encoded_bytes()];
                Some(names.join(&b'\\').to_ascii_lowercase())
            }
            _ => None,
        },
        _ => None,
    };
    let asked = drive(path);
    let of_a_home = asked.is_some() && homes.iter().any(|home| drive(home) == asked);
    !cfg!(windows) || path.is_absolute() && of_a_home
}

/// `path` as a person writes it: on Windows without `\\?\`, unless it needs that.
fn shown(path: &Path) -> String {
    dunce::simplified(path).to_string_lossy().into_owned()
}

/// Hidden by its name, or on Windows by its mark.
fn is_hidden(entry: &DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        let hidden =
            |metadata: std::fs::Metadata| metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0;
        if entry.metadata().is_ok_and(hidden) {
            return true;
        }
    }
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

fn is_inside(home: &Path, path: &Path) -> bool {
    path.starts_with(home)
}

fn open_directory(
    home: &Path,
    path: impl AsRef<Path>,
) -> Result<(String, Vec<FolderEntry>), String> {
    let path = resolve_inside(home, path)?;
    let home = std::fs::canonicalize(home).map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&path).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if is_hidden(&entry) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(entry_path) = std::fs::canonicalize(entry.path()) else {
            continue;
        };
        if !entry_path.is_dir() || !is_inside(&home, &entry_path) {
            continue;
        }
        entries.push(FolderEntry {
            name,
            path: shown(&entry_path),
        });
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    Ok((shown(&path), entries))
}

fn resolve_inside(home: &Path, path: impl AsRef<Path>) -> Result<PathBuf, String> {
    let given = home;
    let home = std::fs::canonicalize(home).map_err(|error| error.to_string())?;
    if !may_be_inside([given, &home], path.as_ref()) {
        return Err(OUTSIDE.to_string());
    }
    let path = std::fs::canonicalize(path).map_err(|error| error.to_string())?;
    if !is_inside(&home, &path) {
        return Err(OUTSIDE.to_string());
    }
    if !path.is_dir() {
        return Err("The selected path is not a folder".to_string());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_returns_directories_only() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(root.path().join("Bravo")).expect("dir");
        std::fs::create_dir(root.path().join("alpha")).expect("dir");
        std::fs::write(root.path().join("notes.txt"), "no").expect("file");

        let (path, entries) = open_directory(root.path(), root.path()).expect("browse");
        let result = HubFolderBrowserResult::opened(path, entries);

        assert!(result.ok);
        assert_eq!(
            result
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "Bravo"]
        );
    }

    #[test]
    fn create_rejects_path_components() {
        let root = tempfile::tempdir().expect("tempdir");
        let result = create_inside(
            root.path(),
            root.path().to_str().expect("path"),
            "../elsewhere",
            &crate::permission::PhonePermission::always(),
        );

        assert!(!result.ok);
        assert_eq!(result.code.as_deref(), Some("invalid_folder_name"));
        assert!(
            !root
                .path()
                .parent()
                .expect("parent")
                .join("elsewhere")
                .exists()
        );
    }

    #[test]
    fn create_is_idempotent_for_the_same_directory() {
        let root = tempfile::tempdir().expect("tempdir");
        let parent = root.path().to_str().expect("path");

        assert!(
            create_inside(
                root.path(),
                parent,
                "work",
                &crate::permission::PhonePermission::always()
            )
            .ok
        );
        assert!(
            create_inside(
                root.path(),
                parent,
                "work",
                &crate::permission::PhonePermission::always()
            )
            .ok
        );
    }

    #[test]
    fn browse_cannot_escape_the_home_boundary() {
        let home = tempfile::tempdir().expect("home");
        let outside = tempfile::tempdir().expect("outside");

        assert!(open_directory(home.path(), outside.path()).is_err());
        assert!(resolve_inside(home.path(), outside.path()).is_err());
    }

    #[test]
    fn a_hidden_folder_is_left_out() {
        let root = tempfile::tempdir().expect("tempdir");
        for name in [".config", "AppData", "work"] {
            std::fs::create_dir(root.path().join(name)).expect("dir");
        }
        #[cfg(windows)]
        attrib("+h", &root.path().join("AppData"));
        let (_, entries) = open_directory(root.path(), root.path()).expect("browse");
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        let shown: &[_] = if cfg!(windows) {
            &["work"]
        } else {
            &["AppData", "work"]
        };
        assert_eq!(names, shown);
    }

    #[cfg(windows)]
    fn attrib(change: &str, path: &Path) {
        let attrib = std::process::Command::new("attrib")
            .arg(change)
            .arg(path)
            .status();
        assert!(attrib.expect("attrib").success());
    }

    /// The phone sends a folder back by the path it was told, which is one a
    /// person can read.
    #[cfg(windows)]
    #[test]
    fn a_folder_is_named_as_a_person_writes_it() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(root.path().join("work")).expect("dir");
        let (home, entries) = open_directory(root.path(), root.path()).expect("browse");
        assert!(!home.starts_with(r"\\"), "{home}");
        let work = &entries[0].path;
        assert_eq!(*work, format!(r"{home}\work"));
        for path in [
            work.clone(),
            work.to_ascii_uppercase(),
            work.replace('\\', "/"),
            format!(r"\\?\{work}"),
        ] {
            let found = resolve(Some(root.path()), &path);
            assert_eq!(found.as_ref(), Ok(work), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn another_computer_is_not_asked_for_a_folder() {
        let root = tempfile::tempdir().expect("tempdir");
        let home = std::fs::canonicalize(root.path()).expect("home");
        for path in [
            r"\\other.invalid\share\work",
            "//other.invalid/share/work",
            r"\\?\UNC\other.invalid\share\work",
            r"\\.\C:\work",
            r"\work",
            "work",
            "C:work",
        ] {
            // By its words alone.
            let homes = [root.path(), home.as_path()];
            assert!(!may_be_inside(homes, Path::new(path)), "{path}");
            let found = resolve_inside(&home, path);
            assert_eq!(found, Err(OUTSIDE.to_string()), "{path}");
        }
    }

    /// A home folder can be a link to another drive, or lie on a share.
    #[cfg(windows)]
    #[test]
    fn a_home_is_known_by_its_given_and_its_real_path() {
        for (given, real, path, known) in [
            (r"C:\Users\me", r"\\?\D:\me", r"D:\me\work", true),
            (r"C:\Users\me", r"\\?\D:\me", r"c:\Users\me\work", true),
            (r"C:\Users\me", r"\\?\D:\me", r"E:\me", false),
            (r"\\Box\me", r"\\?\UNC\box\me", r"\\box\me\work", true),
            (r"\\Box\me", r"\\?\UNC\box\me", r"\\other\me\work", false),
            (r"\\Box\me", r"\\?\UNC\box\me", r"\\box\them", false),
        ] {
            let homes = [Path::new(given), Path::new(real)];
            assert_eq!(may_be_inside(homes, Path::new(path)), known, "{path}");
        }
    }

    /// Windows takes one only with `\\?\` before it.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_a_very_long_path_is_listed_and_opened() {
        let root = tempfile::tempdir().expect("tempdir");
        let permission = crate::permission::PhonePermission::always();
        let name = "a long name for a folder ".repeat(5);
        let mut path = root.path().to_str().expect("path").to_owned();
        for _ in 0..3 {
            let made = create_inside(root.path(), &path, &name, &permission);
            assert!(made.ok, "{:?}", made.detail);
            let (_, entries) = open_directory(root.path(), &path).expect("browse");
            path.clone_from(&entries[0].path);
        }
        assert!(path.len() > 300, "{path}");
        assert_eq!(resolve(Some(root.path()), &path), Ok(path));
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_does_not_lead_out_of_the_home() {
        let root = tempfile::tempdir().expect("tempdir");
        let (home, outside) = (root.path().join("home"), root.path().join("outside"));
        for folder in [&home, &outside] {
            std::fs::create_dir(folder).expect("dir");
        }
        let junction = home.join("work");
        dure_private_files::link_folder(&outside, &junction).expect("junction");
        let found = resolve_inside(&home, &junction);
        assert_eq!(found, Err(OUTSIDE.to_string()));
        let (_, entries) = open_directory(&home, &home).expect("browse");
        assert!(entries.is_empty());
        let permission = crate::permission::PhonePermission::always();
        let made = create_inside(&home, junction.to_str().expect("path"), "new", &permission);
        assert!(!made.ok);
        assert!(!outside.join("new").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_name_windows_reads_as_another_makes_no_folder() {
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().to_str().expect("path");
        let permission = crate::permission::PhonePermission::always();
        for name in ["NUL", "com1.txt", "work.", "work:new", r"a\b", "a/b"] {
            let made = create_inside(root.path(), home, name, &permission);
            assert_eq!(made.code.as_deref(), Some("invalid_folder_name"), "{name}");
        }
    }
}
