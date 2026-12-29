//! Dure 앱 홈(`~/.dure`) 해석 — writable user state의 단일 진실.
//!
//! `~/.hebbian`은 마이그레이션 도구가 제한적으로 읽는 legacy 입력일 뿐이다.
//! 앱의 일반 read/write 경로가 legacy 존재 여부로 authority를 바꾸면 두 루트에
//! 새 상태가 갈라지므로 이 resolver는 항상 canonical `~/.dure`를 돌려준다.
//!
//! env 오버라이드는 `DURE_HOME` 하나만 받는다. `HEBBIAN_HOME`은 이미 hmux
//! discovery 해석에서 "portable 데이터 루트"(하위에 `state/...`를 join)라는
//! 다른 의미로 쓰이고 있어, 여기서 앱 루트로 재해석하면 같은 변수 하나가 두
//! 계층에서 다른 뜻이 된다.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The person's folder, which their own programs start from too.
pub(crate) use dure_agent_transcripts::person_home::folder as person_home;

/// [`person_home`] as text, for what takes no other path.
pub(crate) fn person_home_text() -> Result<String, String> {
    person_home()
        .ok_or_else(|| "Could not find the home directory".to_string())?
        .into_os_string()
        .into_string()
        .map_err(|_| "The home directory's path isn't valid Unicode".to_string())
}

/// Resolve under the explicit home without reading ambient environment.
/// Fixtures must retain their supplied isolation boundary. Callers validate or
/// create this canonical path and fail closed on unsafe entries; legacy state
/// must never become a fallback write destination.
pub fn app_root_under(home: &Path) -> PathBuf {
    dure_session_runtime::host_command::application_home_under(home)
}

/// env 오버라이드 해석 — 순수 함수(테스트용으로 값 주입).
/// 빈 문자열은 미지정으로 본다(러너 픽스처 사고와 같은 규칙).
fn override_from(dure_home: Option<OsString>) -> Option<PathBuf> {
    dure_session_runtime::host_command::application_home_override(dure_home)
}

/// 어떤 규칙이 앱 루트를 정했는가 — 설정 › 데이터 위치가 사용자에게 보여준다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppRootSource {
    /// DURE_HOME env가 지정
    EnvOverride,
    /// canonical ~/.dure 위치. wire 값 `renamed`는 기존 frontend 계약과 호환한다.
    Renamed,
}

/// 실행 환경의 앱 루트와 그 근거. `DURE_HOME` > `$HOME` 아래 선택.
pub fn app_root_resolution() -> Result<(PathBuf, AppRootSource), String> {
    if let Some(overridden) = override_from(std::env::var_os("DURE_HOME")) {
        return Ok((overridden, AppRootSource::EnvOverride));
    }
    let home = dirs::home_dir().ok_or_else(|| "Could not find the home directory".to_string())?;
    Ok((app_root_under(&home), AppRootSource::Renamed))
}

/// Keep the app root at `path` private to this account before anything is
/// put in it, through its one owner
/// (`dure_session_runtime::application_home`): created owner-only when it is
/// missing, made owner-only when this account owns it, refused when another
/// account does, and a link left to its target.
pub(crate) fn ensure_app_root(path: &Path) -> std::io::Result<()> {
    dure_session_runtime::application_home::ensure_application_home(path)?;
    Ok(())
}

/// Lets nobody else open what stands in the app root, off the main thread, as
/// the backend does when it starts (`dure_private_files::close_entries`), and
/// says which entry could not be closed.
#[cfg(windows)]
pub(crate) fn close_entries_in_background() {
    let Ok((root, _)) = app_root_resolution() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("close-app-root".into())
        .spawn(
            move || match dure_private_files::close_entries(&root, |_| true) {
                Ok(closed) => {
                    for (name, error) in closed.left {
                        eprintln!(
                            "[app root] {} stays open to other accounts: {error}",
                            name.display()
                        );
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => eprintln!("[app root] its entries stay as they are: {error}"),
            },
        );
    if let Err(error) = spawned {
        eprintln!("[app root] could not start the check of its entries: {error}");
    }
}

/// The app root this account has when nothing overrides it: under the home
/// directory the system records for the account, not under `$HOME`. A test
/// root sets `HOME` as well as `DURE_HOME`, so only the account's own record
/// tells the person's real root from a disposable one.
pub fn account_app_root() -> Option<PathBuf> {
    account_home().map(|home| app_root_under(&home))
}

/// The home directory the system records for this account, whatever `$HOME`
/// says.
#[cfg(unix)]
pub fn account_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    let mut buffer = vec![0_u8; 16 * 1024];
    // SAFETY: an all-zero `passwd` is a valid value for the call to fill.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call, and the buffer outlives
    // every string the entry points into.
    let status = unsafe {
        libc::getpwuid_r(
            libc::geteuid(),
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: the entry was found, so `pw_dir` is a string in `buffer`.
    let directory = unsafe { CStr::from_ptr(entry.pw_dir) }.to_bytes();
    (!directory.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(directory)))
}

/// The profile folder the system keeps for the account. `dirs` asks the
/// system for it on Windows and reads no environment variable.
#[cfg(windows)]
pub fn account_home() -> Option<PathBuf> {
    dirs::home_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_environment::TestEnvironment;

    #[test]
    fn the_account_root_does_not_follow_home() {
        // A container's uid may have no entry, and then there is no account
        // root at all, which is as far from `HOME` as it gets.
        let before = account_app_root();
        let temporary = tempfile::tempdir().unwrap();
        let _environment = TestEnvironment::set([("HOME", temporary.path())]);
        let during = account_app_root();
        assert_eq!(during, before);
        assert_ne!(during, Some(app_root_under(temporary.path())));
    }

    #[test]
    fn defaults_to_the_canonical_dure_directory() {
        let temporary = tempfile::tempdir().unwrap();
        assert_eq!(
            app_root_under(temporary.path()),
            temporary.path().join(".dure"),
        );
    }

    #[test]
    fn legacy_state_is_never_selected_as_a_writable_root() {
        let temporary = tempfile::tempdir().unwrap();
        let legacy = temporary.path().join(".hebbian");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("migration-input"), b"legacy").unwrap();
        assert_eq!(
            app_root_under(temporary.path()),
            temporary.path().join(".dure"),
        );
        assert_eq!(
            std::fs::read(legacy.join("migration-input")).unwrap(),
            b"legacy"
        );
    }

    #[test]
    fn unsafe_canonical_entry_does_not_redirect_writes_to_legacy() {
        let temporary = tempfile::tempdir().unwrap();
        std::fs::write(temporary.path().join(".dure"), b"x").unwrap();
        std::fs::create_dir(temporary.path().join(".hebbian")).unwrap();
        assert_eq!(
            app_root_under(temporary.path()),
            temporary.path().join(".dure"),
        );
    }

    #[test]
    fn explicit_override_wins_and_empty_is_unset() {
        assert_eq!(
            override_from(Some(OsString::from("/tmp/portable"))),
            Some(PathBuf::from("/tmp/portable")),
        );
        assert_eq!(override_from(Some(OsString::new())), None);
        assert_eq!(override_from(None), None);
    }
}
