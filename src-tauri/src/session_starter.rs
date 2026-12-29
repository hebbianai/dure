//! Installs the bundled pre-signed macOS session starter outside `Dure.app`
//! beside the installed CLI releases (`~/.local/share/hebbian-ide-cli/session-starter/`)
//! so `hmux-runtime` can launch sessions through `launchd` (#4060).
//!
//! Each version of the starter archive lives in its own `<sha256>/` directory
//! with a `current` symlink pointing to the active one. Unchanged releases
//! reuse the existing verified directory without unpacking again, while an
//! intentional starter update installs beside older copies so running sessions
//! keep theirs intact.
#![cfg(target_os = "macos")]

use std::fs::{self, OpenOptions};
use std::io::{self, Cursor, Read};
use std::os::unix::fs::{symlink, DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use dure_code_signature::SecRequirement;
use fs2::FileExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RESOURCE_SUBPATH: &str = "resources/session-starter";
const ARCHIVE_NAME: &str = "session-starter.tar";
const RECEIPT_NAME: &str = "session-starter.json";
const INSTALL_SUBPATH: &str = ".local/share/hebbian-ide-cli/session-starter";
const CURRENT_LINK: &str = "current";
const STARTER_APP: &str = "Dure.app";
const INSTALL_LOCK_NAME: &str = ".install.lock";
const UNFINISHED_PREFIX: &str = ".next-";
const CURRENT_STAGING_PREFIX: &str = ".current-";
const MAX_RECEIPT_BYTES: u64 = 16 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct Receipt {
    sha256: String,
    build: String,
    commit: String,
}

/// Best-effort startup hook: installs the bundled session starter when the
/// stable channel carries one. Failure does not block app startup because
/// sessions fall back to starting directly.
pub(crate) fn ensure_installed_for_channel(channel: &str, resource_dir: &Path) {
    if channel != "stable" {
        return;
    }
    let Some(home) = dirs::home_dir() else {
        return;
    };
    if let Err(error) = ensure_installed(resource_dir, &home, &verify_released_starter) {
        eprintln!("[session-starter] installation skipped: {error}");
    }
}

fn verify_released_starter(app_path: &Path) -> bool {
    let Ok(requirement) = dure_code_signature::released_starter!().parse::<SecRequirement>() else {
        return false;
    };
    dure_code_signature::sealed_code_hash_without_entitlements(app_path, &requirement).is_some()
}

fn ensure_installed(
    resource_dir: &Path,
    home: &Path,
    verify: &dyn Fn(&Path) -> bool,
) -> io::Result<()> {
    let source_dir = resource_dir.join(RESOURCE_SUBPATH);
    let archive_path = source_dir.join(ARCHIVE_NAME);
    let receipt_path = source_dir.join(RECEIPT_NAME);
    if !archive_path.exists() && !receipt_path.exists() {
        return Ok(());
    }

    let receipt = read_receipt(&receipt_path)?;
    let archive_bytes = read_bounded_regular_file(&archive_path, MAX_ARCHIVE_BYTES)?;
    let actual_sha = sha256_hex(&archive_bytes);
    if actual_sha != receipt.sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "session starter archive digest mismatch: expected {}, got {actual_sha}",
                receipt.sha256
            ),
        ));
    }

    let install_root = home.join(INSTALL_SUBPATH);
    prepare_private_root(&install_root)?;
    let _lock = acquire_install_lock(&install_root)?;
    let version_dir = install_root.join(&receipt.sha256);
    let installed_app = version_dir.join(STARTER_APP);
    if is_real_directory(&installed_app) && verify(&installed_app) {
        return point_current_link(&install_root, &receipt.sha256);
    }

    cleanup_stale_staging(&install_root);
    let staging = install_root.join(format!("{UNFINISHED_PREFIX}{}", std::process::id()));
    let _ = remove_path(&staging);
    let result = (|| -> io::Result<()> {
        extract_starter_archive(&archive_bytes, &staging)?;
        let staged_app = staging.join(STARTER_APP);
        if !is_real_directory(&staged_app) || !verify(&staged_app) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unpacked session starter failed verification",
            ));
        }
        // Only remove a pre-existing directory at this exact digest if it
        // failed verification above.
        if version_dir.symlink_metadata().is_ok() {
            remove_path(&version_dir)?;
        }
        fs::rename(&staging, &version_dir)?;
        point_current_link(&install_root, &receipt.sha256)
    })();
    if result.is_err() {
        let _ = remove_path(&staging);
    }
    result
}

fn read_receipt(path: &Path) -> io::Result<Receipt> {
    let bytes = read_bounded_regular_file(path, MAX_RECEIPT_BYTES)?;
    let receipt: Receipt = serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if !is_hex_len(&receipt.sha256, 64, false)
        || !is_hex_len(&receipt.commit, 40, false)
        || !is_uppercase_uuid(&receipt.build)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session starter receipt fields are invalid",
        ));
    }
    Ok(receipt)
}

fn is_hex_len(value: &str, expected_len: usize, uppercase: bool) -> bool {
    value.len() == expected_len
        && value.bytes().all(|byte| {
            byte.is_ascii_digit()
                || if uppercase {
                    (b'A'..=b'F').contains(&byte)
                } else {
                    (b'a'..=b'f').contains(&byte)
                }
        })
}

fn is_uppercase_uuid(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 5
        && is_hex_len(parts[0], 8, true)
        && is_hex_len(parts[1], 4, true)
        && is_hex_len(parts[2], 4, true)
        && is_hex_len(parts[3], 4, true)
        && is_hex_len(parts[4], 12, true)
}

fn read_bounded_regular_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    if meta.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum size",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum size",
        ));
    }
    Ok(bytes)
}

fn acquire_install_lock(install_root: &Path) -> io::Result<fs::File> {
    let lock_path = install_root.join(INSTALL_LOCK_NAME);
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(lock_path)?;
    file.lock_exclusive()?;
    Ok(file)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn prepare_private_root(root: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)?;
    if !is_real_directory(root) {
        return Err(io::Error::other(
            "session starter folder is not a directory",
        ));
    }
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))
}

fn cleanup_stale_staging(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(UNFINISHED_PREFIX) || name.starts_with(CURRENT_STAGING_PREFIX) {
            let _ = remove_path(&entry.path());
        }
    }
}

fn extract_starter_archive(archive_bytes: &[u8], destination: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(destination)?;
    let mut archive = tar::Archive::new(Cursor::new(archive_bytes));
    let mut saw_entry = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let entry_type = entry.header().entry_type();
        let rel_path = safe_starter_entry_path(&entry.path()?)?;
        let target = destination.join(&rel_path);
        saw_entry = true;
        if entry_type.is_dir() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&target)?;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
        } else if entry_type.is_file() {
            if let Some(parent) = target.parent() {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)?;
            }
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents)?;
            // Writing fresh bytes directly strips any extended attributes or
            // quarantine metadata while preserving the executable bit.
            fs::write(&target, &contents)?;
            let exec_bit = entry.header().mode().unwrap_or(0o600) & 0o100;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600 | exec_bit))?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected entry type in session starter archive: {entry_type:?}"),
            ));
        }
    }
    if !saw_entry {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session starter archive is empty",
        ));
    }
    Ok(())
}

fn safe_starter_entry_path(raw: &Path) -> io::Result<PathBuf> {
    let mut clean = PathBuf::new();
    let mut first = None;
    for component in raw.components() {
        match component {
            Component::Normal(part) => {
                if first.is_none() {
                    first = Some(part.to_os_string());
                }
                clean.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "session starter archive contains an unsafe path",
                ));
            }
        }
    }
    if first.as_deref() != Some(std::ffi::OsStr::new(STARTER_APP)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session starter archive contains an entry outside Dure.app",
        ));
    }
    Ok(clean)
}

fn point_current_link(install_root: &Path, sha256: &str) -> io::Result<()> {
    let link = install_root.join(CURRENT_LINK);
    if fs::read_link(&link).ok().as_deref() == Some(Path::new(sha256)) {
        return Ok(());
    }
    if is_real_directory(&link) {
        fs::remove_dir_all(&link)?;
    }
    let staged = install_root.join(format!("{CURRENT_STAGING_PREFIX}{}", std::process::id()));
    let _ = remove_path(&staged);
    symlink(sha256, &staged)?;
    if let Err(error) = fs::rename(&staged, &link) {
        let _ = remove_path(&staged);
        return Err(error);
    }
    Ok(())
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir())
}

fn remove_path(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILD_UUID: &str = "11111111-2222-3333-4444-5555555555AA";
    const COMMIT: &str = "9cb69f688965949756a4392a7c5547e7bbfb5d4f";

    fn build_tar_bytes(
        entries: &[(&str, &[u8], u32)],
        symlink_entry: Option<(&str, &str)>,
    ) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data, mode) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(*mode);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_cksum();
            builder.append_data(&mut header, path, *data).unwrap();
        }
        if let Some((link_path, target)) = symlink_entry {
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_cksum();
            builder.append_link(&mut header, link_path, target).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn seed_resources(root: &Path, archive: &[u8]) -> String {
        let dir = root.join(RESOURCE_SUBPATH);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(ARCHIVE_NAME), archive).unwrap();
        let sha = sha256_hex(archive);
        let receipt = format!(
            "{{\n\t\"sha256\": \"{sha}\",\n\t\"build\": \"{BUILD_UUID}\",\n\t\"commit\": \"{COMMIT}\"\n}}\n"
        );
        fs::write(dir.join(RECEIPT_NAME), receipt).unwrap();
        sha
    }

    #[test]
    fn installs_once_reuses_valid_copy_and_keeps_older_version_on_update() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let resources_v1 = root.path().join("res-v1");
        let tar_v1 = build_tar_bytes(
            &[
                ("Dure.app/Contents/MacOS/Dure", b"starter-v1", 0o755),
                ("Dure.app/Contents/Info.plist", b"<plist/>", 0o644),
            ],
            None,
        );
        let sha_v1 = seed_resources(&resources_v1, &tar_v1);
        let verify_ok = |app: &Path| app.join("Contents/MacOS/Dure").is_file();

        ensure_installed(&resources_v1, &home, &verify_ok).unwrap();
        let install_root = home.join(INSTALL_SUBPATH);
        let v1_app = install_root.join(&sha_v1).join(STARTER_APP);
        assert_eq!(
            fs::read(v1_app.join("Contents/MacOS/Dure")).unwrap(),
            b"starter-v1"
        );
        assert_eq!(
            fs::metadata(v1_app.join("Contents/MacOS/Dure"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::read_link(install_root.join(CURRENT_LINK)).unwrap(),
            Path::new(&sha_v1)
        );

        // Second call leaves the existing verified directory untouched.
        fs::write(v1_app.join("marker"), b"kept").unwrap();
        ensure_installed(&resources_v1, &home, &verify_ok).unwrap();
        assert!(v1_app.join("marker").exists());

        // An updated starter installs beside v1 and switches `current`, leaving v1 intact.
        let resources_v2 = root.path().join("res-v2");
        let tar_v2 = build_tar_bytes(
            &[
                ("Dure.app/Contents/MacOS/Dure", b"starter-v2", 0o755),
                ("Dure.app/Contents/Info.plist", b"<plist/>", 0o644),
            ],
            None,
        );
        let sha_v2 = seed_resources(&resources_v2, &tar_v2);
        ensure_installed(&resources_v2, &home, &verify_ok).unwrap();
        assert_eq!(
            fs::read_link(install_root.join(CURRENT_LINK)).unwrap(),
            Path::new(&sha_v2)
        );
        assert!(v1_app.join("marker").exists());
        assert_eq!(
            fs::read(
                install_root
                    .join(&sha_v2)
                    .join("Dure.app/Contents/MacOS/Dure")
            )
            .unwrap(),
            b"starter-v2"
        );
    }

    #[test]
    fn refuses_tampered_hash_symlink_entries_and_unverified_bundles() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let resources = root.path().join("res");

        // Symlink inside archive is refused.
        let tar_sym = build_tar_bytes(
            &[("Dure.app/Contents/MacOS/Dure", b"starter", 0o755)],
            Some(("Dure.app/Contents/link", "Info.plist")),
        );
        seed_resources(&resources, &tar_sym);
        assert!(ensure_installed(&resources, &home, &|_| true).is_err());

        // Entry outside Dure.app is refused.
        let tar_outside = build_tar_bytes(&[("Other.app/file", b"bad", 0o644)], None);
        seed_resources(&resources, &tar_outside);
        assert!(ensure_installed(&resources, &home, &|_| true).is_err());

        // Digest mismatch is refused.
        let tar_good = build_tar_bytes(&[("Dure.app/Contents/MacOS/Dure", b"ok", 0o755)], None);
        seed_resources(&resources, &tar_good);
        fs::write(
            resources.join(RESOURCE_SUBPATH).join(ARCHIVE_NAME),
            b"corrupted",
        )
        .unwrap();
        assert!(ensure_installed(&resources, &home, &|_| true).is_err());

        // Failed signature verification refuses installation and leaves no current link.
        seed_resources(&resources, &tar_good);
        assert!(ensure_installed(&resources, &home, &|_| false).is_err());
        assert!(!home.join(INSTALL_SUBPATH).join(CURRENT_LINK).exists());
    }

    #[test]
    fn bundled_signed_session_starter_installs_and_passes_release_verification() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let resource_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        ensure_installed(resource_dir, &home, &verify_released_starter).unwrap();
        let installed = home
            .join(INSTALL_SUBPATH)
            .join(CURRENT_LINK)
            .join(STARTER_APP);
        assert!(installed.join("Contents/MacOS/Dure").is_file());
        assert!(verify_released_starter(&installed));
    }
}
