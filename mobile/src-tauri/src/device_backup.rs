//! What this phone keeps stays on it. A device backup (iCloud, or a
//! computer's backup, on iOS; Android's cloud backup and its move to a new
//! phone) carries none of the app's own files or its WebView storage.
//!
//! - **iOS:** each folder the app keeps its data in is excluded from backup
//!   (`NSURLIsExcludedFromBackupKey`, which holds for everything the folder
//!   holds). At every start: the configuration folder (in the App Group,
//!   [`crate::shared_config`], or the app's own) and the WebView's storage
//!   (`Library/WebKit`); the configuration folder again after a device reset
//!   made it anew; and the push key's folder before anything is written
//!   there ([`crate::push_key`]).
//! - **Android:** the manifest's rules leave every domain out of cloud backup
//!   and of a move to another phone (`res/xml/data_extraction_rules.xml`, and
//!   `res/xml/backup_rules.xml` for Android 11 and older). Nothing runs here.

use std::path::{Path, PathBuf};

/// Keep `folder`, and everything it holds, out of device backups. The folder
/// is made first, so what is written there later is excluded too.
#[cfg(target_os = "ios")]
pub fn exclude_from_backup(folder: &Path) -> Result<(), String> {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSNumber, NSString, NSURLIsExcludedFromBackupKey, NSURL};
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("Could not create {}: {error}", folder.display()))?;
    let path = folder
        .to_str()
        .ok_or_else(|| format!("The path of {} is not UTF-8", folder.display()))?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let excluded = NSNumber::new_bool(true);
    let value: &AnyObject = &excluded;
    // SAFETY: this resource key takes an NSNumber holding a BOOL, and the
    // key is a framework constant valid for the process lifetime.
    unsafe { url.setResourceValue_forKey_error(Some(value), NSURLIsExcludedFromBackupKey) }.map_err(
        |error| {
            format!(
                "Could not exclude {} from backup ({})",
                folder.display(),
                error.code()
            )
        },
    )
}

/// Made only: Android's manifest rules keep the app's data out of backups,
/// and other platforms have no device backup of their own.
#[cfg(not(target_os = "ios"))]
pub fn exclude_from_backup(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("Could not create {}: {error}", folder.display()))
}

/// The WebView's storage beside the app's own configuration folder on iOS:
/// `Library/WebKit` for `Library/Application Support/<identifier>`.
fn webview_storage(own_config: &Path) -> Option<PathBuf> {
    let support = own_config.parent()?;
    let library = support.parent()?;
    let shaped = support.file_name()? == "Application Support" && library.file_name()? == "Library";
    shaped.then(|| library.join("WebKit"))
}

/// The folders to keep out of backups: the configuration folder the app
/// uses, the app's own when that is another one and something is left there,
/// and the WebView's storage.
fn backup_folders(own_config: &Path, config_root: &Path, own_holds_data: bool) -> Vec<PathBuf> {
    let mut folders = vec![config_root.to_path_buf()];
    if own_config != config_root && own_holds_data {
        folders.push(own_config.to_path_buf());
    }
    folders.extend(webview_storage(own_config));
    folders
}

/// Keep this phone's configuration and WebView storage out of device
/// backups. A folder that cannot be excluded is said and skipped: this never
/// stops the app.
pub fn keep_out_of_backups(own_config: &Path, config_root: &Path) {
    for folder in backup_folders(own_config, config_root, own_config.exists()) {
        if let Err(error) = exclude_from_backup(&folder) {
            eprintln!("A device backup may still copy this phone's data: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "/sandbox/Library/Application Support/dev.hebbian.ide.mobile";
    const SHARED: &str = "/group/config";

    #[test]
    fn keeps_the_configuration_and_the_webview_storage_out_of_backups() {
        assert_eq!(
            backup_folders(Path::new(OWN), Path::new(SHARED), false),
            [
                PathBuf::from(SHARED),
                PathBuf::from("/sandbox/Library/WebKit")
            ]
        );
        // What the move into the group left behind in the app's own folder too.
        assert_eq!(
            backup_folders(Path::new(OWN), Path::new(SHARED), true),
            [
                PathBuf::from(SHARED),
                PathBuf::from(OWN),
                PathBuf::from("/sandbox/Library/WebKit")
            ]
        );
        // Without the group the app's own folder is the configuration folder.
        assert_eq!(
            backup_folders(Path::new(OWN), Path::new(OWN), true),
            [PathBuf::from(OWN), PathBuf::from("/sandbox/Library/WebKit")]
        );
    }

    /// The move into the App Group decides by whether the app's own folder
    /// exists (`shared_config::adopt`): excluding must never make it.
    #[test]
    fn never_makes_the_apps_own_folder() {
        let folder = tempfile::tempdir().unwrap();
        let own = folder.path().join("own");
        let shared = folder.path().join("shared");
        keep_out_of_backups(&own, &shared);
        assert!(!own.exists());
        assert!(shared.is_dir());
    }

    #[test]
    fn names_no_webview_storage_outside_the_ios_layout() {
        for own in [
            "/data/user/0/dev.hebbian.ide.mobile",
            "/sandbox/Documents/dev.hebbian.ide.mobile",
            "/Application Support/dev.hebbian.ide.mobile",
        ] {
            assert_eq!(webview_storage(Path::new(own)), None, "{own}");
        }
    }
}
