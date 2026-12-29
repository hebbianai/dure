//! A GUI process keeps its original PATH even after an installer changes it.
//! Read both values for each launch, without changing the process environment.

use std::collections::HashSet;
use std::ffi::OsString;
#[cfg(windows)]
use std::io;

pub(super) mod cli;

const MAX_UNITS: usize = 32_767;
// Keep the registry type and the unexpanded text together for the second read.
type Value = (u32, String);

pub(super) fn with_path(
    variables: impl Iterator<Item = (OsString, OsString)>,
    path: Option<OsString>,
) -> impl Iterator<Item = (OsString, OsString)> {
    variables
        .filter(|(key, _)| !key.as_encoded_bytes().eq_ignore_ascii_case(b"PATH"))
        .chain(path.map(|value| ("PATH".into(), value)))
}

#[cfg(windows)]
pub(super) fn current(inherited: Option<OsString>) -> Option<OsString> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let machine = read(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
    );
    let user = read(HKEY_CURRENT_USER, "Environment");
    from_registry(machine.as_deref(), user.as_deref(), inherited, |name| {
        std::env::var(name).ok()
    })
}

#[cfg(windows)]
fn read(root: windows_sys::Win32::System::Registry::HKEY, key: &str) -> Option<String> {
    Some(
        read_value(root, key)
            .ok()?
            .map(|(_, text)| text)
            .unwrap_or_default(),
    )
}

#[cfg(windows)]
fn read_value(
    root: windows_sys::Win32::System::Registry::HKEY,
    key: &str,
) -> io::Result<Option<Value>> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{RRF_NOEXPAND, RRF_RT_ANY, RegGetValueW};

    let key: Vec<_> = key.encode_utf16().chain([0]).collect();
    // One read up to the Windows environment variable limit, including its NUL.
    let mut data = vec![0u16; MAX_UNITS + 1];
    let mut bytes = std::mem::size_of_val(data.as_slice()) as u32;
    let mut kind = 0;
    // SAFETY: Both names are terminated, and the live output buffer holds exactly `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            windows_sys::w!("Path"),
            RRF_RT_ANY | RRF_NOEXPAND,
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match status {
        // An account need not have a Path of its own.
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS if bytes % 2 == 0 => registry_text(kind, &data[..bytes as usize / 2])
            .map(|text| Some((kind, text)))
            .ok_or_else(|| io::ErrorKind::InvalidData.into()),
        ERROR_SUCCESS => Err(io::ErrorKind::InvalidData.into()),
        _ => Err(io::Error::from_raw_os_error(status as i32)),
    }
}

fn registry_text(kind: u32, units: &[u16]) -> Option<String> {
    // Win32 registry types REG_SZ and REG_EXPAND_SZ.
    if !matches!(kind, 1 | 2) {
        return None;
    }
    let text = units.strip_suffix(&[0]).unwrap_or(units);
    if text.contains(&0) {
        return None;
    }
    String::from_utf16(text).ok()
}

fn expand(mut text: &str, lookup: &impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut expanded = String::new();
    while let Some((before, rest)) = text.split_once('%') {
        let Some((name, after)) = rest.split_once('%') else {
            break;
        };
        expanded.push_str(before);
        if let Some(value) = lookup(name) {
            expanded.push_str(&value);
        } else {
            expanded.push('%');
            expanded.push_str(name);
            expanded.push('%');
        }
        // Bound repeated references even before joining. A UTF-16 unit
        // contributes at most three UTF-8 bytes.
        if expanded.len() > 3 * MAX_UNITS {
            return None;
        }
        text = after;
    }
    expanded.push_str(text);
    Some(expanded)
}

fn from_registry(
    machine: Option<&str>,
    user: Option<&str>,
    inherited: Option<OsString>,
    lookup: impl Fn(&str) -> Option<String>,
) -> Option<OsString> {
    let expanded = |value: &str| expand(value, &lookup);
    let (Some(machine), Some(user)) = (machine.and_then(expanded), user.and_then(expanded)) else {
        return inherited;
    };
    if machine.is_empty() && user.is_empty() {
        return inherited;
    }
    // Keep the native quoting of paths containing a separator. Which entries
    // can name a provider folder is still decided by program_files::folders_in.
    let mut seen = HashSet::new();
    let entries = [
        Some(machine.as_ref()),
        Some(user.as_ref()),
        inherited.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|value| !value.is_empty())
    .flat_map(std::env::split_paths)
    .filter(|path| {
        path.to_str()
            .is_none_or(|name| seen.insert(name.to_uppercase()))
    });
    std::env::join_paths(entries)
        .ok()
        .filter(|path| path.to_string_lossy().encode_utf16().count() <= MAX_UNITS)
        .or(inherited)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env::{join_paths, split_paths};

    #[test]
    fn machine_then_user_then_launch_only_folders_keep_the_first_spelling() {
        let machine = join_paths(["/System", "/Shared", "/system"]).unwrap();
        let user = join_paths(["/SHARED", "/My Tools"]).unwrap();
        let inherited = join_paths(["/Extra", "/my tools", "/SYSTEM", "/extra"]).unwrap();
        assert_eq!(
            from_registry(machine.to_str(), user.to_str(), Some(inherited), |_| None),
            Some(join_paths(["/System", "/Shared", "/My Tools", "/Extra"]).unwrap())
        );
    }

    #[test]
    fn both_values_expand_once_and_keep_unknown_names_literal() {
        let lookup = |name: &str| match name {
            "SystemRoot" => Some("/Windows".into()),
            "USERPROFILE" => Some("/Users/Pat".into()),
            _ => None,
        };
        assert_eq!(
            from_registry(
                Some("%SystemRoot%/bin"),
                Some("%USERPROFILE%/%UNKNOWN%/tools"),
                Some("%USERPROFILE%/inherited".into()),
                lookup,
            ),
            Some(
                join_paths([
                    "/Windows/bin",
                    "/Users/Pat/%UNKNOWN%/tools",
                    "%USERPROFILE%/inherited"
                ])
                .unwrap()
            )
        );
    }

    #[test]
    fn a_failed_read_or_non_text_value_preserves_the_original_path() {
        let text = [65, 0];
        assert_eq!(registry_text(1, &text).as_deref(), Some("A"));
        assert_eq!(registry_text(2, &text).as_deref(), Some("A"));
        let binary = registry_text(3, &text);
        assert_eq!(binary, None);
        for (machine, user) in [(None, Some("/user")), (Some("/system"), binary.as_deref())] {
            let original = join_paths(["/First", "/FIRST", "/Last"]).unwrap();
            assert_eq!(
                from_registry(machine, user, Some(original.clone()), |_| None),
                Some(original)
            );
        }
    }

    #[test]
    fn an_empty_value_does_not_add_a_folder_or_hide_the_other_value() {
        assert_eq!(
            from_registry(Some(""), Some("/user"), None, |_| None),
            Some("/user".into())
        );
        assert_eq!(from_registry(Some(""), Some(""), None, |_| None), None);
    }

    #[test]
    fn a_copied_environment_has_one_current_path_even_when_the_old_key_was_mixed_case() {
        let inherited = [
            ("Path".into(), "old".into()),
            ("PATHEXT".into(), ".EXE".into()),
        ];
        let variables = with_path(inherited.into_iter(), Some("new".into())).collect::<Vec<_>>();
        assert_eq!(
            variables,
            [
                ("PATHEXT".into(), ".EXE".into()),
                ("PATH".into(), "new".into())
            ]
        );
    }

    #[test]
    fn an_unusable_value_never_turns_into_a_partial_path() {
        assert_eq!(registry_text(1, &[65, 0, 66, 0]), None);
        assert_eq!(registry_text(2, &[0xd800, 0]), None);
        assert_eq!(
            from_registry(Some("/ok"), Some("%LONG%"), Some("/old".into()), |_| Some(
                "x".repeat(32_768)
            )),
            Some("/old".into())
        );
    }

    #[test]
    fn the_next_check_finds_a_program_outside_the_launch_path() {
        let root = tempfile::tempdir().unwrap();
        let inherited = root.path().join("old");
        let added = root.path().join("new");
        let program = added.join("claude.exe");
        let check = |user: &str| {
            let path = from_registry(Some(""), Some(user), Some(inherited.clone().into()), |_| {
                None
            })?;
            split_paths(&path)
                .map(|folder| folder.join("claude.exe"))
                .find(|file| file.is_file())
        };
        assert_eq!(check(""), None);
        std::fs::create_dir(&added).unwrap();
        std::fs::write(&program, b"fixture").unwrap();
        assert_eq!(check(""), None);
        assert_eq!(check(added.to_str().unwrap()), Some(program));
    }
}
