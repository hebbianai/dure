//! The stable app's entry on the account's PATH. Only compare expanded
//! spellings. Write back the original text with the one entry added or removed.

#[cfg(windows)]
use super::read_value;
use super::{MAX_UNITS, Value, expand};
use std::io::{self, Write};
use std::path::Path;

fn entries(text: &str) -> io::Result<Vec<&str>> {
    let mut quoted = false;
    let parts = text
        .split(|c| {
            if c == '"' {
                quoted = !quoted;
            }
            c == ';' && !quoted
        })
        .collect();
    if quoted || text.contains('\0') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(parts)
}

fn spelling(folder: &str) -> String {
    folder
        .trim()
        .trim_matches('"')
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_uppercase()
}

#[derive(Debug, PartialEq)]
enum Edit {
    Keep,
    Set(Value),
    Delete,
}

fn append(old: Option<&Value>, folder: &str, home: &str) -> io::Result<Edit> {
    // A new Path is REG_EXPAND_SZ. Never introduce another entry or a variable.
    if folder.is_empty() || folder.contains([';', '"', '\0', '%']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (kind, text) = old.map_or((2, ""), |(kind, text)| (*kind, text.as_str()));
    let wanted = spelling(folder);
    for entry in entries(text)? {
        let expanded = expand(entry, &|name| {
            name.eq_ignore_ascii_case("USERPROFILE")
                .then(|| home.to_owned())
        })
        .ok_or(io::ErrorKind::InvalidData)?;
        if spelling(&expanded) == wanted {
            return Ok(Edit::Keep);
        }
    }
    // Even a trailing empty entry belongs to the person. Give ours its own separator.
    let separator = if text.is_empty() { "" } else { ";" };
    let next = format!("{text}{separator}{folder}");
    // Use the Windows environment variable limit of 32,767 UTF-16 units,
    // reserving one for the terminating NUL so the whole value can be read back.
    if next.encode_utf16().count() >= MAX_UNITS {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Edit::Set((kind, next)))
}

fn remove(old: &Value, folder: &str, created: bool) -> io::Result<Edit> {
    let mut parts = entries(&old.1)?;
    // Only the literal entry we appended is ours. Leave a person's respelling alone.
    let Some(index) = parts.iter().rposition(|entry| *entry == folder) else {
        return Ok(Edit::Keep);
    };
    parts.remove(index);
    if created && parts.is_empty() {
        return Ok(Edit::Delete);
    }
    Ok(Edit::Set((old.0, parts.join(";"))))
}

fn update(
    receipt: &Path,
    install: bool,
    folder: &str,
    home: &str,
    mut read: impl FnMut() -> io::Result<Option<Value>>,
    write: impl FnOnce(Option<Value>) -> io::Result<()>,
) -> io::Result<()> {
    if install && receipt.try_exists()? {
        return Ok(());
    }
    let before = read()?;
    let edit = if install {
        let next = append(before.as_ref(), folder, home)?;
        // Reserve ownership before writing. Even a timeout during the broadcast
        // must not cause a later update to undo the person's manual removal.
        let state = match (&before, &next) {
            (_, Edit::Keep) => "present",
            (None, _) => "created",
            _ => "added",
        };
        let mut file =
            tempfile::NamedTempFile::new_in(receipt.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        file.write_all(state.as_bytes())?;
        file.persist_noclobber(receipt)?;
        next
    } else {
        let Some(old) = &before else { return Ok(()) };
        let created = match std::fs::read(receipt)?.as_slice() {
            b"added" => false,
            b"created" => true,
            b"present" => return Ok(()),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        remove(old, folder, created)?
    };
    let next = match edit {
        Edit::Keep => return Ok(()),
        Edit::Set(value) => Some(value),
        Edit::Delete => None,
    };
    let result = read().and_then(|now| {
        if now != before {
            return Err(io::Error::other("Path changed during the update"));
        }
        write(next)
    });
    if install && result.is_err() {
        std::fs::remove_file(receipt)?;
    }
    result
}

fn app_companion(program: &Path) -> bool {
    program.ends_with("bin/dure-control-plane.exe")
        && program
            .ancestors()
            .nth(3)
            .is_some_and(|versions| versions.ends_with("resources/dure-cli/versions"))
}

#[cfg(windows)]
fn write_value(key: &str, value: Option<&Value>) -> io::Result<()> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RegDeleteKeyValueW, RegSetKeyValueW,
    };
    let key: Vec<_> = key.encode_utf16().chain([0]).collect();
    let name = windows_sys::w!("Path");
    // SAFETY: The names and string data are terminated and live through the
    // call. The byte count includes the terminator.
    let status = unsafe {
        if let Some((kind, text)) = value {
            let data: Vec<_> = text.encode_utf16().chain([0]).collect();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name,
                *kind,
                data.as_ptr().cast(),
                std::mem::size_of_val(data.as_slice()) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name)
        }
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(())
}

/// Adds or retires the stable app's one command for this Windows account.
///
/// # Errors
///
/// The caller is outside the installed app, or the edit could not be made safely.
#[cfg(windows)]
pub fn update_cli_path(home: &str, install: bool) -> io::Result<()> {
    use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    if !app_companion(&std::env::current_exe()?)
        || !Path::new(home).is_absolute()
        || !std::env::var("USERPROFILE").is_ok_and(|profile| spelling(&profile) == spelling(home))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let root = Path::new(home)
        .join(".local")
        .join("share")
        .join("hebbian-ide-cli");
    // The person's `dure`: it starts through the installation's launcher, as
    // `~/.local/bin/dure` does elsewhere. `current/commands` is for agents.
    let folder = root.join("bin");
    if install && !folder.join("dure.exe").is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    update(
        &folder.join(".windows-cli-path"),
        install,
        folder.to_str().ok_or(io::ErrorKind::InvalidData)?,
        home,
        || read_value(HKEY_CURRENT_USER, "Environment"),
        |value| {
            write_value("Environment", value.as_ref())?;
            // SAFETY: The message names a static terminated string. A hung
            // window gets at most 200 ms. Node also bounds the entire helper.
            unsafe {
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    windows_sys::w!("Environment") as isize,
                    SMTO_ABORTIFHUNG,
                    200,
                    std::ptr::null_mut(),
                );
            }
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = r"C:\Users\Pat";
    const COMMANDS: &str = r"C:\Users\Pat\.local\share\hebbian-ide-cli\bin";

    #[test]
    fn the_server_and_the_promoted_copy_cannot_edit_path() {
        for (base, allowed) in [
            ("Dure/resources/dure-cli", true),
            (".local/share/hebbian-ide-cli", false),
            ("server", false),
        ] {
            let program = std::path::Path::new(base).join("versions/v1/bin/dure-control-plane.exe");
            assert_eq!(app_companion(&program), allowed);
        }
    }

    #[cfg(windows)]
    #[test]
    fn private_test_key_round_trips_both_types_without_expansion() {
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_EXPAND_SZ, REG_SZ, RegDeleteKeyW,
        };
        let key = format!(
            r"Software\DurePathTest-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let read = || read_value(HKEY_CURRENT_USER, &key).unwrap();
        assert_eq!(read(), None);
        for kind in [REG_SZ, REG_EXPAND_SZ] {
            let old = (kind, "%USERPROFILE%;a;;".to_owned());
            write_value(&key, Some(&old)).unwrap();
            assert_eq!(read(), Some(old.clone()));
            let root = tempfile::tempdir().unwrap();
            let receipt = root.path().join("receipt");
            let change = |install| {
                update(
                    &receipt,
                    install,
                    COMMANDS,
                    HOME,
                    || read_value(HKEY_CURRENT_USER, &key),
                    |next| write_value(&key, next.as_ref()),
                )
                .unwrap()
            };
            change(true);
            assert_eq!(read(), Some((kind, format!("{};{COMMANDS}", old.1))));
            change(false);
            assert_eq!(read(), Some(old));
        }
        write_value(&key, None).unwrap();
        assert_eq!(read(), None);
        let name: Vec<_> = key.encode_utf16().chain([0]).collect();
        // SAFETY: The terminated name belongs to this test alone.
        assert_eq!(
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, name.as_ptr()) },
            0
        );
    }

    #[test]
    fn appending_and_removing_restore_the_raw_value_and_type() {
        for kind in [1, 2] {
            for old in ["", ";", "a;;b;", r#""a;b";%NAME%;A;a;a;;"#] {
                let before = (kind, old.to_owned());
                let separator = if old.is_empty() { "" } else { ";" };
                let after = (kind, format!("{old}{separator}{COMMANDS}"));
                assert_eq!(
                    append(Some(&before), COMMANDS, HOME).unwrap(),
                    Edit::Set(after.clone())
                );
                assert_eq!(remove(&after, COMMANDS, false).unwrap(), Edit::Set(before));
            }
        }
        let new = (2, COMMANDS.to_owned());
        assert_eq!(
            append(None, COMMANDS, HOME).unwrap(),
            Edit::Set(new.clone())
        );
        assert_eq!(remove(&new, COMMANDS, true).unwrap(), Edit::Delete);
    }

    #[test]
    fn existing_spellings_and_other_entries_are_never_rewritten() {
        for entry in [
            COMMANDS.to_owned(),
            format!("{COMMANDS}\\"),
            COMMANDS.to_uppercase().replace('\\', "/"),
            format!("\"{}\"", COMMANDS.replace(HOME, "%userprofile%")),
        ] {
            let old = (1, format!("A;;{entry};\"x;y\";"));
            assert_eq!(append(Some(&old), COMMANDS, HOME).unwrap(), Edit::Keep);
        }
        let edited = (
            2,
            format!(r#""other;{COMMANDS}";;{COMMANDS};{COMMANDS};later;"#),
        );
        assert_eq!(
            remove(&edited, COMMANDS, true).unwrap(),
            Edit::Set((2, format!(r#""other;{COMMANDS}";;{COMMANDS};later;"#)))
        );
        assert_eq!(
            remove(&(2, format!("{COMMANDS}-other")), COMMANDS, false).unwrap(),
            Edit::Keep
        );
    }

    #[test]
    fn unsafe_edits_refuse_truncation_and_ambiguous_entries() {
        for old in ["a\0b", "\"no end", &"😀".repeat(MAX_UNITS / 2)] {
            assert!(append(Some(&(2, old.into())), COMMANDS, HOME).is_err());
        }
        assert!(append(None, "two;folders", HOME).is_err());
        let fits = "a".repeat(MAX_UNITS - COMMANDS.len() - 2);
        assert!(append(Some(&(1, fits.clone())), COMMANDS, HOME).is_ok());
        assert!(append(Some(&(1, fits + "a")), COMMANDS, HOME).is_err());
    }

    #[test]
    fn only_a_successful_addition_is_owned_and_a_manual_removal_sticks() {
        let root = tempfile::tempdir().unwrap();
        let receipt = root.path().join("receipt");
        let value = std::cell::RefCell::new(None);
        let install = || {
            update(
                &receipt,
                true,
                COMMANDS,
                HOME,
                || Ok(value.borrow().clone()),
                |next| {
                    value.replace(next);
                    Ok(())
                },
            )
        };
        install().unwrap();
        assert_eq!(*value.borrow(), Some((2, COMMANDS.to_owned())));
        value.replace(None);
        install().unwrap();
        assert_eq!(*value.borrow(), None);
        update(
            &receipt,
            true,
            COMMANDS,
            HOME,
            || panic!("already handled"),
            |_| panic!("already handled"),
        )
        .unwrap();
    }

    #[test]
    fn read_and_write_failures_leave_no_claim_and_uninstall_preserves_later_edits() {
        let root = tempfile::tempdir().unwrap();
        let receipt = root.path().join("receipt");
        let denied = || Err(io::ErrorKind::PermissionDenied.into());
        assert!(
            update(&receipt, true, COMMANDS, HOME, denied, |_| panic!(
                "unreadable"
            ))
            .is_err()
        );
        assert!(!receipt.exists());
        assert!(
            update(
                &receipt,
                true,
                COMMANDS,
                HOME,
                || Ok(None),
                |_| Err(io::ErrorKind::PermissionDenied.into())
            )
            .is_err()
        );
        assert!(!receipt.exists());
        update(&receipt, true, COMMANDS, HOME, || Ok(None), |_| Ok(())).unwrap();
        let mut written = None;
        update(
            &receipt,
            false,
            COMMANDS,
            HOME,
            || Ok(Some((1, format!("{COMMANDS};;last;")))),
            |next| {
                written = next;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(written, Some((1, ";last;".to_owned())));
    }

    #[test]
    fn an_existing_entry_is_not_ours_and_a_changed_type_cancels_the_write() {
        let root = tempfile::tempdir().unwrap();
        let receipt = root.path().join("receipt");
        let mut kinds = [1, 2].into_iter();
        let raced = update(
            &receipt,
            true,
            COMMANDS,
            HOME,
            || Ok(Some((kinds.next().unwrap(), "old".into()))),
            |_| panic!("changed"),
        );
        assert!(raced.is_err());
        assert!(!receipt.exists());
        for install in [true, false] {
            update(
                &receipt,
                install,
                COMMANDS,
                HOME,
                || Ok(Some((2, COMMANDS.into()))),
                |_| panic!("already there"),
            )
            .unwrap();
        }
    }
}
