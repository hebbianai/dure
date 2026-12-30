//! The helper runs from a copy outside Dure.app: macOS judges a program
//! inside an app as that app, wherever in it the program lies, and then the
//! permission would be Dure's.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const UNFINISHED: &str = ".next-";

pub enum Placement {
    ExistingOnly,
    InstallIfNeeded,
}

/// The copy of `carried` in `folder` and its identity. Only the recording
/// request may install or replace it. `identify` names a whole, unchanged
/// program and nothing else, so a changed copy is never opened.
pub fn placed(
    carried: &Path,
    folder: &Path,
    placement: Placement,
    identify: &dyn Fn(&Path) -> Option<String>,
) -> io::Result<(PathBuf, String)> {
    let name = carried
        .file_name()
        .ok_or_else(|| io::Error::other("the helper has no name"))?;
    let wanted =
        identify(carried).ok_or_else(|| io::Error::other("this app carries no whole helper"))?;
    let place = folder.join(name);
    if is_real_directory(&place) && identify(&place).as_deref() == Some(&wanted) {
        return Ok((place, wanted));
    }
    if matches!(placement, Placement::ExistingOnly) {
        return Err(io::ErrorKind::NotFound.into());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    if !is_real_directory(folder) {
        return Err(io::Error::other("the helper's folder is a link"));
    }
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    // What an interrupted copy left.
    for entry in fs::read_dir(folder)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(UNFINISHED) {
            remove(&entry.path())?;
        }
    }
    let next = folder.join(format!("{UNFINISHED}{}", std::process::id()));
    let made = copy_tree(carried, &next).and_then(|()| {
        if identify(&next).as_deref() != Some(&wanted) {
            return Err(io::Error::other("the helper's copy is not whole"));
        }
        remove(&place)?;
        fs::rename(&next, &place)
    });
    if made.is_err() {
        let _ = remove(&next);
    }
    made.map(|()| (place, wanted))
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Copies names, bytes and the right to run, and nothing else: `fs::copy`
/// would bring the mark of a downloaded file along, and macOS would ask about
/// opening the helper.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let found = fs::symlink_metadata(from)?;
    if found.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if !found.is_file() {
        return Err(io::Error::other(
            "the helper holds something that is no file",
        ));
    }
    fs::write(to, fs::read(from)?)?;
    let run = found.permissions().mode() & 0o100;
    fs::set_permissions(to, fs::Permissions::from_mode(0o600 | run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Placement::{ExistingOnly, InstallIfNeeded};

    /// Stands in for the signature: the program's bytes, unless marked broken.
    fn identify(path: &Path) -> Option<String> {
        let text = fs::read_to_string(path.join("Contents/run")).ok()?;
        (!text.contains("broken")).then_some(text)
    }

    fn app(root: &Path, text: &str) -> PathBuf {
        let app = root.join("carried/Helper.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(app.join("Contents/run"), text).unwrap();
        fs::set_permissions(app.join("Contents/run"), fs::Permissions::from_mode(0o755)).unwrap();
        app
    }

    fn names(folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[test]
    fn the_copy_is_private_runs_and_is_kept_while_it_is_the_same() {
        let root = tempfile::tempdir().unwrap();
        let carried = app(root.path(), "one");
        let folder = root.path().join("home/helper");
        let (place, identity) = placed(&carried, &folder, InstallIfNeeded, &identify).unwrap();
        assert_eq!(
            (place.clone(), identity.as_str()),
            (folder.join("Helper.app"), "one")
        );
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&place.join("Contents/run")), 0o700);
        fs::write(place.join("mark"), "").unwrap();
        placed(&carried, &folder, ExistingOnly, &identify).unwrap();
        placed(&carried, &folder, InstallIfNeeded, &identify).unwrap();
        assert!(place.join("mark").exists(), "the same copy is left alone");
    }

    #[test]
    fn preparation_neither_installs_nor_repairs_the_copy() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("helper");
        let carried = app(root.path(), "one");
        assert!(placed(&carried, &folder, ExistingOnly, &identify).is_err());
        assert!(!folder.exists());
        let (place, _) = placed(&carried, &folder, InstallIfNeeded, &identify).unwrap();
        let carried = app(root.path(), "two");
        assert!(placed(&carried, &folder, ExistingOnly, &identify).is_err());
        assert_eq!(identify(&place).as_deref(), Some("one"));
    }

    #[test]
    fn an_older_and_a_changed_copy_are_replaced_and_leave_nothing() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("helper");
        let install = |text| placed(&app(root.path(), text), &folder, InstallIfNeeded, &identify);
        let (place, _) = install("one").unwrap();
        fs::create_dir(folder.join(".next-1")).unwrap();
        install("two").unwrap();
        assert_eq!(identify(&place).as_deref(), Some("two"));
        assert_eq!(names(&folder), ["Helper.app"]);
        fs::write(place.join("Contents/run"), "broken").unwrap();
        install("two").unwrap();
        assert_eq!(identify(&place).as_deref(), Some("two"));
        assert_eq!(names(&folder), ["Helper.app"]);
    }

    #[test]
    fn a_link_in_the_copys_place_is_replaced_and_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let carried = app(root.path(), "one");
        let folder = root.path().join("helper");
        fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&carried, folder.join("Helper.app")).unwrap();
        assert!(placed(&carried, &folder, ExistingOnly, &identify).is_err());
        let (place, _) = placed(&carried, &folder, InstallIfNeeded, &identify).unwrap();
        assert!(is_real_directory(&place));
        assert_eq!(identify(&carried).as_deref(), Some("one"));
    }

    #[test]
    fn an_app_whose_own_helper_is_changed_places_nothing() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("helper");
        let carried = app(root.path(), "broken");
        assert!(placed(&carried, &folder, InstallIfNeeded, &identify).is_err());
        assert!(!folder.exists());
    }
}
