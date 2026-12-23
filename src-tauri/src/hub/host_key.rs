//! Puts this app's key on a full Host, whose own hub then takes the person's
//! answers about its phones from this app (`phone_answers.rs`, #3460).
//!
//! It goes there over the SSH of the Host's backend profile, to the machine that
//! proved its pinned key. No operation of the backend sets it.

use super::host_hub::HostHubFailure;
use crate::dure_backend_transport::OneMachine;
use dure_phone_hub::signed_answers::{KeyFile, KEY_FILE};

/// Put `key` on `machine`. A key of another app stays, and its backend then says
/// so, unless `replace`: only the person decides that, on the card.
pub(super) async fn put(
    machine: &OneMachine,
    key: &str,
    replace: bool,
) -> Result<(), HostHubFailure> {
    let failed = |why: String| HostHubFailure::new("host_hub_computer_not_ready", why);
    let printed = machine
        .run_script(&script(key, replace).map_err(failed)?)
        .await
        .map_err(|error| HostHubFailure::new(error.code(), error.message_without_route()))?;
    match printed.trim() {
        "this" | "other" => Ok(()),
        _ => Err(failed("The server's answer could not be read".into())),
    }
}

/// The Dure home is where setting up a server's backend puts it
/// (`cli/lib/backend-install-host.mjs`). A new file is whole before it has its
/// name, and takes the name of another only where that is meant.
fn script(key: &str, replace: bool) -> Result<String, String> {
    if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("This app's key could not be read".into());
    }
    let file =
        serde_json::to_string(&KeyFile { key: key.into() }).map_err(|error| error.to_string())?;
    let kept = if replace {
        ""
    } else {
        r#"if [ -e "$file" ] || [ -L "$file" ]; then
  if [ -f "$file" ] && [ ! -L "$file" ] && [ "$(cat "$file")" = "$want" ]; then echo this; else echo other; fi
  exit 0
fi"#
    };
    let place = if replace {
        r#"mv -f "$staged" "$file""#
    } else {
        // Fails where a file came to be there meanwhile, which then stays.
        r#"if ! ln "$staged" "$file"; then
  if [ -e "$file" ] || [ -L "$file" ]; then echo other; exit 0; fi
  exit 1
fi"#
    };
    Ok(format!(
        r#"set -eu
umask 077
home="${{HOME:?}}/.dure"
file="$home/{KEY_FILE}"
want='{file}'
{kept}
if [ -d "$file" ]; then exit 1; fi
staged=$(mktemp "$home/.{KEY_FILE}.XXXXXX")
trap 'rm -f "${{staged:?}}"' EXIT
printf '%s\n' "$want" > "$staged"
chmod 600 "$staged"
[ "$(cat "$staged")" = "$want" ]
{place}
echo this
"#
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    /// What the script says in a home at `home`, as a server's shell runs it.
    fn run(home: &Path, key: &str, replace: bool) -> Option<String> {
        use std::io::Write as _;
        let mut shell = std::process::Command::new("sh")
            .arg("-s")
            .env("HOME", home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let script = script(key, replace).unwrap();
        let mut input = shell.stdin.take().unwrap();
        input.write_all(script.as_bytes()).unwrap();
        drop(input);
        let ended = shell.wait_with_output().unwrap();
        let said = String::from_utf8(ended.stdout).unwrap();
        ended.status.success().then(|| said.trim().to_owned())
    }

    #[test]
    fn the_key_is_put_there_once_and_replaces_another_only_when_told() {
        let home = tempfile::tempdir().unwrap();
        // No backend was ever set up there.
        assert_eq!(run(home.path(), "aa", false), None);
        let dure = home.path().join(".dure");
        std::fs::create_dir(&dure).unwrap();
        let file = dure.join(KEY_FILE);
        let kept = || {
            let bytes = std::fs::read(&file).unwrap();
            serde_json::from_slice::<KeyFile>(&bytes).unwrap().key
        };
        for (key, replace, said, now) in [
            ("aa", false, "this", "aa"),
            ("aa", false, "this", "aa"),
            ("bb", false, "other", "aa"),
            ("bb", true, "this", "bb"),
        ] {
            assert_eq!(run(home.path(), key, replace).as_deref(), Some(said));
            assert_eq!(kept(), now);
        }
        let mode = || std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), 0o600);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(run(home.path(), "bb", true).as_deref(), Some("this"));
        assert_eq!(mode(), 0o600);
        // Nothing it wrote on the way is left.
        assert_eq!(std::fs::read_dir(&dure).unwrap().count(), 1);
    }

    #[test]
    fn a_link_is_replaced_and_never_followed() {
        let home = tempfile::tempdir().unwrap();
        let dure = home.path().join(".dure");
        std::fs::create_dir(&dure).unwrap();
        let elsewhere = home.path().join("elsewhere");
        std::fs::write(&elsewhere, "kept").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dure.join(KEY_FILE)).unwrap();
        assert_eq!(run(home.path(), "aa", false).as_deref(), Some("other"));
        assert_eq!(run(home.path(), "aa", true).as_deref(), Some("this"));
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"kept");
        assert!(!dure.join(KEY_FILE).is_symlink());
    }

    #[test]
    fn only_a_key_gets_into_the_script() {
        for key in ["", "aa'; true; '", "zz"] {
            assert!(script(key, true).is_err(), "{key}");
        }
    }
}
