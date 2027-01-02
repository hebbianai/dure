//! Claude 실측 rate-limit 수집기 설치.
//!
//! Claude Code 로컬 로그에는 provider가 계산한 한도 %가 없다. 공식 statusLine
//! 훅의 stdin JSON에는 `rate_limits.five_hour/seven_day.{used_percentage,
//! resets_at}`가 실측으로 온다(Pro/Max, 첫 응답 이후). 여기서는 그 값을
//! 앱 루트(`~/.dure`, 또는 `DURE_HOME`)의 캐시로 남기는 수집 스크립트를
//! `~/.claude/settings.json`의 statusLine으로 설치한다 — Keychain/비공개 API
//! 없이 정직한 실측 %를 얻는 경로. 스크립트는 앱 루트에 놓이고, 자기가 놓인
//! 폴더에 읽은 값을 남긴다.
//!
//! 원칙: 사용자가 이미 자기 statusLine을 쓰고 있으면 절대 덮어쓰지 않는다
//! (상태 "foreign"으로 보고만 한다). 설치는 우리 스크립트일 때만.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// settings.json statusLine command에서 우리 것임을 식별하는 마커.
const COLLECTOR_MARKER: &str = "/claude-statusline-collector";
/// The script's file in the app root.
const SCRIPT_FILE: &str = "claude-statusline-collector.py";
/// How the second line of every script the app generated begins. A version
/// follows it from version 2 on; raise the version with every change to
/// [`COLLECTOR_SCRIPT`], so an install of an older one moves to it.
const GENERATED_HEADER: &str = "# Dure Claude rate-limit collector";

/// The script keeps each profile's latest reading, by profile key, where
/// the usage reader reads it
/// (`dure_provider_profile::login_usage::CLAUDE_STATUS_LINE_READINGS`), and
/// names that folder itself.
const COLLECTOR_SCRIPT: &str = r#"#!/usr/bin/env python3
# Dure Claude rate-limit collector, version 3 (auto-generated — hand edits are overwritten).
# Claude Code statusLine stdin JSON의 rate_limits를 캐시로 남긴다. 출력은 없어
# 상태줄에는 아무것도 표시되지 않는다.
#
# 계정별 캐시: Claude의 transcript 저장소(~/.claude/projects)는 계정 오버레이가
# 심링크로 공유하므로 로그만으로는 계정 귀속이 불가능하다. 반면 이 훅은 실제로
# 그 계정의 CLAUDE_CONFIG_DIR 안에서 돌고 있으므로, 자기 프로필 키를 알고 있다 —
# 계정별 한도 %를 정확히 가를 수 있는 유일한 지점이다.
import json, os, sys, tempfile, time

# The Dure folder: the app keeps this script in it, so the readings land
# where the app reads them, whatever folder DURE_HOME names.
DURE_HOME = os.path.dirname(os.path.abspath(__file__))
ACCOUNT_ROOT = os.path.realpath(os.path.join(DURE_HOME, "accounts"))


def profile_key():
    """이 훅이 도는 credential 프로필 키. 우리 계정 루트 바로 아래일 때만
    그 디렉터리 이름을 쓰고, 그 밖(미설정·사용자 지정 경로)은 'default'."""
    cfg = os.environ.get("CLAUDE_CONFIG_DIR") or ""
    if not cfg:
        return "default"
    cfg = os.path.realpath(os.path.abspath(os.path.expanduser(cfg)))
    if os.path.dirname(cfg) != ACCOUNT_ROOT:
        return "default"
    leaf = os.path.basename(cfg)
    ok = leaf and all(c.isalnum() or c in "._-" for c in leaf) and not leaf.startswith(".")
    return leaf if ok else "default"


def write_json(path, payload):
    directory = os.path.dirname(path)
    tmp = None
    try:
        os.makedirs(directory, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=directory, prefix=".rate-limits-")
        with os.fdopen(fd, "w") as f:
            json.dump(payload, f)
        os.replace(tmp, path)
        tmp = None
    except Exception:
        pass
    finally:
        # mkstemp는 실패해도 파일을 남긴다 — 상태줄 훅은 매 응답마다 도므로
        # 정리하지 않으면 잔여물이 계속 쌓인다.
        if tmp:
            try:
                os.unlink(tmp)
            except Exception:
                pass


try:
    data = json.load(sys.stdin)
except Exception:
    sys.exit(0)
rl = data.get("rate_limits")
if not isinstance(rl, dict) or not rl:
    sys.exit(0)
payload = {"captured_at": int(time.time()), "rate_limits": rl}
write_json(os.path.join(DURE_HOME, "usage", "claude-rate-limits", profile_key() + ".json"), payload)
"#;

#[derive(Serialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum CollectorState {
    /// 우리 수집기가 statusLine으로 설치돼 있음
    Installed,
    /// statusLine 미설정 — 설치 가능
    NotInstalled,
    /// 사용자가 다른 statusLine을 쓰는 중 — 건드리지 않는다
    Foreign,
}

fn home_dir() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| "Could not find the home directory".to_string())
}

/// The app root as the app resolves it (`DURE_HOME` first), which keeps the
/// script and its readings.
fn app_root() -> Result<PathBuf, String> {
    Ok(crate::app_home::app_root_resolution()?.0)
}

fn settings_path(home: &Path) -> PathBuf {
    home.join(".claude/settings.json")
}

fn script_path(app_root: &Path) -> PathBuf {
    app_root.join(SCRIPT_FILE)
}

fn read_settings(path: &Path) -> Result<serde_json::Value, String> {
    match std::fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content)
            .map_err(|e| format!("Could not parse settings.json; it will not be modified: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(serde_json::Value::Object(Default::default()))
        }
        Err(e) => Err(format!("Could not read settings.json: {e}")),
    }
}

/// settings의 statusLine 상태 분류 (순수 로직 — 테스트 대상).
pub(crate) fn statusline_state(settings: &serde_json::Value) -> CollectorState {
    let Some(status_line) = settings.get("statusLine").filter(|v| !v.is_null()) else {
        return CollectorState::NotInstalled;
    };
    let command = status_line.get("command").and_then(|c| c.as_str()).unwrap_or("");
    if command.contains(COLLECTOR_MARKER) {
        CollectorState::Installed
    } else {
        CollectorState::Foreign
    }
}

/// statusLine에 수집기를 심는다 (순수 로직). foreign이면 거부.
pub(crate) fn plan_install(
    settings: &mut serde_json::Value,
    command: &str,
) -> Result<(), String> {
    match statusline_state(settings) {
        CollectorState::Foreign => Err(
            "A different statusLine is already configured and will not be overwritten. Integrate it manually in ~/.claude/settings.json."
                .to_string(),
        ),
        _ => {
            let Some(obj) = settings.as_object_mut() else {
                return Err("The top-level value in settings.json is not an object".to_string());
            };
            obj.insert(
                "statusLine".to_string(),
                serde_json::json!({ "type": "command", "command": command }),
            );
            Ok(())
        }
    }
}

/// Claude 계정 오버레이의 settings.json 경로들. 계정마다 CLAUDE_CONFIG_DIR가
/// 다르므로 canonical settings.json만 고쳐서는 그 계정 세션의 statusLine이
/// 설치되지 않는다 — 계정별 실측 %가 영영 수집되지 않는 원인.
fn claude_account_settings(app_root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(app_root.join("accounts")) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("claude-"))
        })
        .map(|path| path.join("settings.json"))
        .collect();
    out.sort();
    out
}

/// 계정 오버레이에 수집기를 전파한다. 최선 노력 — 사용자가 그 계정에 자기
/// statusLine을 뒀으면(foreign) 절대 건드리지 않고 건너뛴다. 계정은 설치
/// 이후에도 새로 생기므로 상태 조회 때마다 다시 맞춘다.
fn propagate_to_accounts(app_root: &Path, command: &str) {
    for path in claude_account_settings(app_root) {
        point_at(&path, command);
    }
}

/// Point the statusLine in the settings at `path` to `command` when it
/// [wants it](wants_command). Best effort: a file that cannot be read or
/// written is left as it is.
fn point_at(path: &Path, command: &str) {
    let Ok(mut settings) = read_settings(path) else {
        return;
    };
    if wants_command(&settings, command) && plan_install(&mut settings, command).is_ok() {
        let _ = write_settings(path, &settings);
    }
}

/// Whether the settings should run `command`: they have no statusLine yet,
/// or one the app wrote runs a script no current app keeps: one that is
/// gone, or an older version of the generated script, such as the one left
/// in `$HOME/.dure` from before `DURE_HOME` named this app root. A script
/// of this version or a newer one is left to the app that keeps it, which
/// reads its readings in its own app root.
fn wants_command(settings: &serde_json::Value, command: &str) -> bool {
    match statusline_state(settings) {
        CollectorState::NotInstalled => true,
        CollectorState::Foreign => false,
        CollectorState::Installed => {
            let installed = settings["statusLine"]["command"].as_str();
            installed != Some(command)
                && installed
                    .and_then(installed_script)
                    .is_some_and(|script| superseded(&script))
        }
    }
}

/// The script a command [`collector_command`] wrote runs: a quoted path to
/// a file named as the app names its script. `None` for any other command,
/// which is left as it is.
fn installed_script(command: &str) -> Option<PathBuf> {
    let script = PathBuf::from(command.strip_prefix('"')?.strip_suffix('"')?);
    (script.file_name()? == SCRIPT_FILE).then_some(script)
}

/// Whether no current app keeps the script: it is gone, or it is an older
/// version of the generated script. A file the app did not generate is not.
fn superseded(script: &Path) -> bool {
    match std::fs::read_to_string(script) {
        Ok(text) => generated_version(&text)
            .zip(generated_version(COLLECTOR_SCRIPT))
            .is_some_and(|(installed, current)| installed < current),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The version of a script the app generated, from its header line: 1 for
/// the first ones, which named none. `None` for any other text.
fn generated_version(text: &str) -> Option<u32> {
    let header = text.lines().nth(1)?.strip_prefix(GENERATED_HEADER)?;
    let Some(numbered) = header.strip_prefix(", version ") else {
        return Some(1);
    };
    numbered.split_whitespace().next()?.parse().ok()
}

fn script_is_current(script: &Path) -> bool {
    std::fs::read_to_string(script).is_ok_and(|current| current == COLLECTOR_SCRIPT)
}

/// 디스크의 수집 스크립트를 현재 버전으로 맞춘다. 스크립트는 자동 생성물이라
/// 앱이 업데이트되면 내용이 바뀐다 — 재설치를 사용자에게 시키지 않으려면
/// 설치돼 있는 동안 스스로 최신을 유지해야 한다(계정별 캐시 도입이 그 예).
/// Whether the app root now holds the current script.
fn ensure_script_current(app_root: &Path) -> bool {
    script_is_current(&script_path(app_root)) || write_script(app_root).is_ok()
}

/// Write the current script into the app root, which the root's owner keeps
/// private before anything is put in it.
fn write_script(app_root: &Path) -> Result<(), String> {
    crate::app_home::ensure_app_root(app_root)
        .map_err(|e| format!("Could not create the app data directory: {e}"))?;
    let script = script_path(app_root);
    std::fs::write(&script, COLLECTOR_SCRIPT)
        .map_err(|e| format!("Could not write the collector script: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Could not set collector script permissions: {e}"))?;
    }
    Ok(())
}

fn write_settings(path: &Path, settings: &serde_json::Value) -> Result<(), String> {
    let pretty = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    let path = path
        .to_str()
        .ok_or("Could not write settings.json: its path is not Unicode")?;
    // Every Claude session reads this file, so it is replaced whole. It is the
    // person's own: its mode or access list stays, and so does a link.
    crate::files::write_local(path, &(pretty + "\n"))
        .map(drop)
        .map_err(|e| format!("Could not write settings.json: {e}"))
}

fn collector_command(script: &Path) -> String {
    // 공백 경로에도 안전하게 — statusLine command는 셸로 실행된다.
    format!("\"{}\"", script.to_string_lossy())
}

#[tauri::command(async)]
pub fn claude_collector_status() -> Result<CollectorState, String> {
    if cfg!(windows) {
        return Ok(CollectorState::NotInstalled);
    }
    collector_status(&home_dir()?, &app_root()?)
}

#[tauri::command(async)]
pub fn claude_collector_install() -> Result<CollectorState, String> {
    if cfg!(windows) {
        return Err("Claude Code can't start the collector, a Python script, on Windows".into());
    }
    install_collector(&home_dir()?, &app_root()?)
}

/// The collector's state in Claude Code's settings under `home`, for the app
/// root at `app_root`.
fn collector_status(home: &Path, app_root: &Path) -> Result<CollectorState, String> {
    let settings_file = settings_path(home);
    let state = statusline_state(&read_settings(&settings_file)?);
    // 설치돼 있는 동안은 스스로 최신을 유지한다: 스크립트 갱신, 이 앱
    // 루트로의 재지정, 설치 이후에 생긴 계정 오버레이로의 전파. 스크립트를
    // 쓰지 못했으면 아무 설정도 그쪽으로 돌리지 않는다.
    if state == CollectorState::Installed && ensure_script_current(app_root) {
        let command = collector_command(&script_path(app_root));
        point_at(&settings_file, &command);
        propagate_to_accounts(app_root, &command);
    }
    Ok(state)
}

fn install_collector(home: &Path, app_root: &Path) -> Result<CollectorState, String> {
    // foreign 거부를 파일 산출보다 먼저 — 거부 시 잔여물(스크립트/백업)을 안 남긴다.
    let settings_file = settings_path(home);
    let mut settings = read_settings(&settings_file)?;
    let command = collector_command(&script_path(app_root));
    plan_install(&mut settings, &command)?;

    write_script(app_root)?;

    // 처음 설치할 때만 원본을 남겨둔다 — 설치 반복으로 백업이 덮이지 않게.
    let backup = settings_file.with_extension("json.hebbian-backup");
    if settings_file.exists() && !backup.exists() {
        std::fs::copy(&settings_file, &backup).map_err(|e| format!("Could not back up settings: {e}"))?;
    }
    if let Some(parent) = settings_file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not create ~/.claude: {e}"))?;
    }
    write_settings(&settings_file, &settings)?;
    propagate_to_accounts(app_root, &command);
    Ok(CollectorState::Installed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_settings_is_not_installed_and_installs() {
        let mut s = json!({});
        assert_eq!(statusline_state(&s), CollectorState::NotInstalled);
        plan_install(&mut s, "/Users/x/.dure/claude-statusline-collector.py").unwrap();
        assert_eq!(statusline_state(&s), CollectorState::Installed);
        assert_eq!(s["statusLine"]["type"], "command");
    }

    #[test]
    fn install_preserves_other_settings_keys() {
        let mut s = json!({"model": "fable", "hooks": {"Stop": []}});
        plan_install(&mut s, "/h/.dure/claude-statusline-collector.py").unwrap();
        assert_eq!(s["model"], "fable");
        assert!(s["hooks"]["Stop"].is_array());
    }

    #[test]
    fn foreign_statusline_is_reported_and_never_overwritten() {
        let mut s = json!({"statusLine": {"type": "command", "command": "~/bin/my-status.sh"}});
        assert_eq!(statusline_state(&s), CollectorState::Foreign);
        assert!(plan_install(&mut s, "/h/.dure/claude-statusline-collector.py").is_err());
        assert_eq!(s["statusLine"]["command"], "~/bin/my-status.sh");
    }

    #[test]
    fn quoted_command_path_still_classifies_as_ours() {
        // 설치 시 공백 경로 대비로 경로를 인용한다 — 마커 판별이 유지돼야 한다.
        let mut s = json!({});
        plan_install(&mut s, "\"/Users/a b/.dure/claude-statusline-collector.py\"").unwrap();
        assert_eq!(statusline_state(&s), CollectorState::Installed);
    }

    #[test]
    fn null_statusline_counts_as_not_installed() {
        let s = json!({"statusLine": null});
        assert_eq!(statusline_state(&s), CollectorState::NotInstalled);
    }

    #[test]
    fn reinstall_is_idempotent() {
        let mut s = json!({});
        plan_install(&mut s, "/h/.dure/claude-statusline-collector.py").unwrap();
        plan_install(&mut s, "/h/.dure/claude-statusline-collector.py").unwrap();
        assert_eq!(statusline_state(&s), CollectorState::Installed);
    }

    fn account(app_root: &Path, leaf: &str, settings: serde_json::Value) -> PathBuf {
        let dir = app_root.join("accounts").join(leaf);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, settings.to_string()).unwrap();
        path
    }

    /// 계정 오버레이는 CLAUDE_CONFIG_DIR가 달라 canonical settings.json을 읽지
    /// 않는다 — 전파하지 않으면 그 계정의 실측 %가 영영 수집되지 않는다.
    #[test]
    fn propagate_installs_into_claude_account_overlays_only() {
        let temp = tempfile::tempdir().unwrap();
        let app_root = temp.path();
        let mine = account(app_root, "claude-second", json!({"model": "fable"}));
        let codex = account(app_root, "codex-crispy", json!({}));
        propagate_to_accounts(app_root, "\"/h/.dure/claude-statusline-collector.py\"");

        let updated: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&mine).unwrap()).unwrap();
        assert_eq!(statusline_state(&updated), CollectorState::Installed);
        assert_eq!(updated["model"], "fable", "기존 키를 보존해야 한다");
        let untouched: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&codex).unwrap()).unwrap();
        assert!(untouched.get("statusLine").is_none(), "codex 계정은 대상이 아니다");
    }

    #[test]
    fn propagate_never_overwrites_a_foreign_account_statusline() {
        let temp = tempfile::tempdir().unwrap();
        let app_root = temp.path();
        let path = account(
            app_root,
            "claude-second",
            json!({"statusLine": {"type": "command", "command": "~/bin/mine.sh"}}),
        );
        propagate_to_accounts(app_root, "\"/h/.dure/claude-statusline-collector.py\"");
        let after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after["statusLine"]["command"], "~/bin/mine.sh");
    }

    /// 스크립트는 자동 생성물이다 — 앱이 바뀌면 재설치 없이 스스로 최신이 돼야
    /// 계정별 캐시 같은 변경이 기존 설치에도 적용된다.
    #[test]
    fn ensure_script_current_rewrites_a_stale_script() {
        let temp = tempfile::tempdir().unwrap();
        let app_root = temp.path().join("dure");
        std::fs::create_dir(&app_root).unwrap();
        std::fs::write(script_path(&app_root), "# old version\n").unwrap();
        ensure_script_current(&app_root);
        assert_eq!(
            std::fs::read_to_string(script_path(&app_root)).unwrap(),
            COLLECTOR_SCRIPT
        );
    }

    /// With `DURE_HOME` set, the script goes into that folder, made private
    /// by its owner, and nothing is put in `$HOME/.dure`. Unix only: on
    /// Windows the home folder does not come from `HOME`, and the command
    /// would write the account's real Claude settings.
    #[cfg(unix)]
    #[test]
    fn install_puts_the_script_in_the_app_root_dure_home_names() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let app_root = temp.path().join("dure");
        std::fs::create_dir(&home).unwrap();
        let _environment = crate::test_environment::TestEnvironment::set([
            ("HOME", home.as_os_str()),
            ("DURE_HOME", app_root.as_os_str()),
        ]);

        assert_eq!(
            claude_collector_install().unwrap(),
            CollectorState::Installed
        );

        assert_eq!(
            std::fs::read_to_string(script_path(&app_root)).unwrap(),
            COLLECTOR_SCRIPT
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&app_root).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let settings = read_settings(&settings_path(&home)).unwrap();
        assert_eq!(
            settings["statusLine"]["command"],
            collector_command(&script_path(&app_root))
        );
        assert!(!home.join(".dure").exists());
    }

    #[cfg(unix)]
    fn command_in(path: &Path) -> String {
        read_settings(path).unwrap()["statusLine"]["command"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// The header of the scripts the app generated before versions.
    const FIRST_VERSION: &str = "#!/usr/bin/env python3\n\
        # Dure Claude rate-limit collector (auto-generated — hand edits are overwritten).\n";

    #[test]
    fn generated_scripts_carry_their_version() {
        assert_eq!(generated_version(COLLECTOR_SCRIPT), Some(3));
        assert_eq!(generated_version(FIRST_VERSION), Some(1));
        assert_eq!(generated_version("#!/bin/sh\necho mine\n"), None);
    }

    /// A changed script needs a higher version, or an install of the one
    /// before it is never moved to it. When this fails, raise the version in
    /// the script's header and pin both here.
    #[test]
    fn a_changed_script_raises_its_version() {
        use sha2::{Digest as _, Sha256};

        assert_eq!(
            (
                generated_version(COLLECTOR_SCRIPT),
                format!("{:x}", Sha256::digest(COLLECTOR_SCRIPT)),
            ),
            (
                Some(3),
                "3e17a13cae374326fd357f3a906739008f190f6a68e285c468b248a549b594c2".to_string(),
            ),
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_change_keeps_the_mode_of_the_settings_and_a_link_to_them() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let [file, link] = ["kept.json", "settings.json"].map(|name| temp.path().join(name));
        std::fs::write(&file, "{}").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink("kept.json", &link).unwrap();
        write_settings(&link, &json!({"model": "fable"})).unwrap();
        assert!(link.is_symlink());
        assert_eq!(read_settings(&file).unwrap(), json!({"model": "fable"}));
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// An install the app made for another Dure folder runs a script no
    /// current app keeps: an older generated version, such as the one left in
    /// `$HOME/.dure` from before `DURE_HOME` named this app root, or one that
    /// is gone. The status check points it, and the account overlays, at this
    /// app root's script. A script of this version or a newer one belongs to
    /// the app root that keeps it, and a statusLine the person wrote stays
    /// theirs, so both are left.
    #[cfg(unix)]
    #[test]
    fn status_points_an_abandoned_collector_at_this_app_root() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let app_root = temp.path().join("dure");
        let script_in = |folder: &str, text: &str| {
            let folder = temp.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(script_path(&folder), text).unwrap();
            script_path(&folder)
        };
        let settings = settings_path(&home);
        let install = |command: &str| {
            let mut value = json!({"model": "fable"});
            plan_install(&mut value, command).unwrap();
            std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
            write_settings(&settings, &value).unwrap();
        };
        let ours = collector_command(&script_path(&app_root));

        let earlier = collector_command(&script_in("home/.dure", FIRST_VERSION));
        install(&earlier);
        let overlay = account(
            &app_root,
            "claude-work",
            json!({"statusLine": {"type": "command", "command": earlier}}),
        );
        assert_eq!(
            collector_status(&home, &app_root).unwrap(),
            CollectorState::Installed
        );
        assert_eq!(command_in(&settings), ours);
        assert_eq!(command_in(&overlay), ours);
        assert_eq!(read_settings(&settings).unwrap()["model"], "fable");

        install(&collector_command(
            &temp.path().join("gone").join(SCRIPT_FILE),
        ));
        collector_status(&home, &app_root).unwrap();
        assert_eq!(command_in(&settings), ours);

        let newer = COLLECTOR_SCRIPT.replacen(", version 3 ", ", version 4 ", 1);
        for kept in [
            collector_command(&script_in("other", COLLECTOR_SCRIPT)),
            collector_command(&script_in("newer", &newer)),
            collector_command(&script_in("mine", "#!/bin/sh\necho mine\n")),
            collector_command(
                &temp
                    .path()
                    .join("bin/claude-statusline-collector-wrapper.sh"),
            ),
            format!("python3 {}", script_in("wrapped", FIRST_VERSION).display()),
        ] {
            install(&kept);
            collector_status(&home, &app_root).unwrap();
            assert_eq!(command_in(&settings), kept);
        }
    }

    /// Runs the script with the session's JSON on stdin, as a statusLine
    /// command runs. Through `python3`, so the file just written is never
    /// executed while a forked test process may still hold it open.
    #[cfg(unix)]
    fn run_script(app_root: &Path, home: &Path, config_dir: Option<&Path>) {
        use std::io::Write as _;

        let mut command = std::process::Command::new("python3");
        command
            .arg(script_path(app_root))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", home)
            .stdin(std::process::Stdio::piped());
        if let Some(config_dir) = config_dir {
            command.env("CLAUDE_CONFIG_DIR", config_dir);
        }
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"rate_limits":{"five_hour":{"used_percentage":12}}}"#)
            .unwrap();
        assert!(child.wait().unwrap().success());
    }

    /// The script finds the Dure folder by where it is kept, so its readings
    /// land where the app reads them, not under `$HOME/.dure`. Each profile's
    /// reading is its own: no file holds whichever reported last.
    #[cfg(unix)]
    #[test]
    fn the_script_keeps_its_readings_in_its_own_app_root() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let app_root = temp.path().join("dure");
        std::fs::create_dir(&home).unwrap();
        write_script(&app_root).unwrap();
        let profile = app_root.join("accounts/claude-work");
        std::fs::create_dir_all(&profile).unwrap();

        run_script(&app_root, &home, None);
        run_script(&app_root, &home, Some(&profile));

        let readings =
            app_root.join(dure_provider_profile::login_usage::CLAUDE_STATUS_LINE_READINGS);
        for reading in [
            readings.join("default.json"),
            readings.join("claude-work.json"),
        ] {
            let value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&reading).unwrap()).unwrap();
            assert_eq!(
                value["rate_limits"]["five_hour"]["used_percentage"], 12,
                "{reading:?}"
            );
        }
        assert!(!home.join(".dure").exists());
        assert!(!app_root.join("claude-rate-limits.json").exists());
    }
}
