use crate::host_tools::{sha256_hex, HostTool, HostTools};
use dure_session_runtime::host_command::{HELPER_OPERATIONS, HELPER_PROTOCOL};
use serde::Deserialize;

const MAX_CAPABILITIES_BYTES: usize = 4 * 1024;
const MAX_EARLIER_HELPERS: usize = 3;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HelperResponse {
    schema_version: u8,
    value: HelperCapabilities,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HelperCapabilities {
    protocol: String,
    operations: Vec<String>,
}

fn unavailable(detail: impl std::fmt::Display) -> String {
    format!("remote_git_checkout_capability_unavailable: {detail}")
}

fn validate_capabilities(result: &crate::ssh::ExecResult) -> Result<(), String> {
    if result.code != 0
        || result.stdout.is_empty()
        || result.stdout.len() > MAX_CAPABILITIES_BYTES
        || !result.stderr.is_empty()
    {
        return Err(unavailable("helper capability probe failed"));
    }
    let response: HelperResponse = serde_json::from_str(&result.stdout).map_err(unavailable)?;
    let expected = HELPER_OPERATIONS;
    if response.schema_version != 1
        || response.value.protocol != HELPER_PROTOCOL
        || response.value.operations.len() != expected.len()
        || !response
            .value
            .operations
            .iter()
            .zip(expected)
            .all(|(actual, expected)| actual == expected)
    {
        return Err(unavailable("helper capability contract is incompatible"));
    }
    Ok(())
}

fn prepare_upload(opts: &crate::ssh::SshOptions) -> Result<String, String> {
    let result = crate::ssh::exec_once(
        opts,
        "set -eu; umask 077; helper_root=\"$HOME/.local/share/dure/remote-tools/dure-git-checkout-helper\"; mkdir -p \"$helper_root\"; chmod 700 \"$helper_root\"; helper_upload=$(mktemp \"$helper_root/.upload.XXXXXX\"); printf 'staging=%s\\n' \"$helper_upload\"",
    )
    .map_err(unavailable)?;
    if result.code != 0 {
        return Err(unavailable(result.stderr.trim()));
    }
    let staging = result
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("staging="))
        .unwrap_or_default();
    let Some((root, suffix)) = staging.rsplit_once("/.upload.") else {
        return Err(unavailable("remote staging path is invalid"));
    };
    if !root.starts_with('/')
        || suffix.len() != 6
        || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return Err(unavailable("remote staging path is invalid"));
    }
    Ok(staging.to_string())
}

fn exact_path(staging: &str, digest: &str) -> Result<String, String> {
    let (root, _) = staging
        .rsplit_once("/.upload.")
        .ok_or_else(|| unavailable("remote staging path is invalid"))?;
    Ok(format!("{root}/{digest}"))
}

fn cleanup(opts: &crate::ssh::SshOptions, staging: &str) {
    let _ = crate::ssh::exec_once(
        opts,
        &format!("rm -f -- {}", crate::shell_words::quote(staging)),
    );
}

/// The exact helper build where an earlier call left it, checked by its digest
/// and by running it. Anything else there is left to the upload.
fn installed(opts: &crate::ssh::SshOptions, digest: &str) -> Option<String> {
    let result = crate::ssh::exec_once(opts, &installed_script(digest)).ok()?;
    let (path, capabilities) = result.stdout.split_once('\n')?;
    if !path.starts_with('/') || !path.ends_with(&format!("/{digest}")) {
        return None;
    }
    validate_capabilities(&crate::ssh::ExecResult {
        code: result.code,
        stdout: capabilities.to_string(),
        stderr: result.stderr,
    })
    .ok()?;
    Some(path.to_string())
}

/// A helper an earlier Dure left there, newest first: each is named for its
/// own digest, and only one with this app's exact protocol counts.
fn earlier(opts: &crate::ssh::SshOptions) -> Option<String> {
    let listing = crate::ssh::exec_once(
        opts,
        "ls -1t \"$HOME/.local/share/dure/remote-tools/dure-git-checkout-helper\"",
    )
    .ok()?;
    let found = digests(&listing.stdout)
        .take(MAX_EARLIER_HELPERS)
        .find_map(|digest| installed(opts, digest));
    found
}

/// The names that are digests; they become part of a shell line.
fn digests(listing: &str) -> impl Iterator<Item = &str> {
    listing.lines().filter(|name| {
        name.len() == 64
            && name
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn installed_script(digest: &str) -> String {
    let script = format!(
        r#"exact="$HOME/.local/share/dure/remote-tools/dure-git-checkout-helper/{digest}"
[ ! -L "$exact" ] && [ -f "$exact" ] && [ -x "$exact" ] || exit 3
sum=$(if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi < "$exact")
[ "${{sum%% *}}" = {digest} ] || exit 3
printf '%s\n' "$exact"
"$exact" capabilities-v1"#
    );
    format!("sh -c {}", crate::shell_words::quote(&script))
}

fn ensure_inner(
    opts: &crate::ssh::SshOptions,
    bytes: &[u8],
    digest: &str,
) -> Result<String, String> {
    let staging = prepare_upload(opts)?;
    let result = (|| {
        crate::ssh::upload(opts, &staging, bytes, crate::ssh::UploadCheck::Sha256)
            .map_err(unavailable)?;
        let staged_probe = crate::ssh::exec_once(
            opts,
            &format!(
                "chmod 700 {staging} && {staging} capabilities-v1",
                staging = crate::shell_words::quote(&staging),
            ),
        )
        .map_err(unavailable)?;
        validate_capabilities(&staged_probe)?;

        let exact = exact_path(&staging, digest)?;
        let activation = crate::ssh::exec_once(
            opts,
            &format!(
                "set -eu; staging={staging}; exact={exact}; if [ -L \"$exact\" ] || {{ [ -e \"$exact\" ] && [ ! -f \"$exact\" ]; }}; then exit 1; fi; if [ ! -e \"$exact\" ]; then ln \"$staging\" \"$exact\" 2>/dev/null || true; fi; [ ! -L \"$exact\" ] && [ -f \"$exact\" ] && [ -x \"$exact\" ] && cmp -s \"$staging\" \"$exact\"; rm -f \"$staging\"",
                staging = crate::shell_words::quote(&staging),
                exact = crate::shell_words::quote(&exact),
            ),
        )
        .map_err(unavailable)?;
        if activation.code != 0 {
            return Err(unavailable("could not activate the exact helper build"));
        }
        let exact_probe = crate::ssh::exec_once(
            opts,
            &format!("{} capabilities-v1", crate::shell_words::quote(&exact)),
        )
        .map_err(unavailable)?;
        validate_capabilities(&exact_probe)?;
        Ok(exact)
    })();
    if result.is_err() {
        cleanup(opts, &staging);
    }
    result
}

/// Provisions the helper a request then runs. Nothing resident is needed across
/// requests.
pub(crate) fn ensure<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    opts: &crate::ssh::SshOptions,
) -> Result<String, String> {
    ensure_with(&HostTools::of(app, opts).map_err(unavailable)?, opts)
}

/// For stopping and closing what runs there, which must not wait for a
/// download: this app's helper, else an earlier one at once, else as `ensure`.
/// Everything else needs this app's own, above all what deletes files.
pub(crate) fn ensure_for_closing<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    opts: &crate::ssh::SshOptions,
) -> Result<String, String> {
    let tools = HostTools::of(app, opts).map_err(unavailable)?;
    provide(&tools, opts, || earlier(opts))
}

pub(crate) fn ensure_with(
    tools: &HostTools,
    opts: &crate::ssh::SshOptions,
) -> Result<String, String> {
    provide(tools, opts, || None)
}

fn provide(
    tools: &HostTools,
    opts: &crate::ssh::SshOptions,
    earlier: impl FnOnce() -> Option<String>,
) -> Result<String, String> {
    let triple =
        crate::remote_platform::detect_remote_triple(opts).map_err(|error| match error {
            crate::remote_platform::RemotePlatformError::Probe(detail) => unavailable(detail),
            crate::remote_platform::RemotePlatformError::Unsupported { system, machine } => {
                unavailable(format!("unsupported remote platform {system} {machine}"))
            }
        })?;
    choose(
        tools,
        triple,
        |digest| {
            installed(opts, digest)
                .inspect(|_| tools.provided())
                .or_else(earlier)
        },
        |bytes, digest| ensure_inner(opts, bytes, digest).inspect(|_| tools.provided()),
    )
}

/// The helper that is `there` for this app's digest, else this app's own bytes
/// through `upload`, which may need a download first.
fn choose(
    tools: &HostTools,
    triple: &str,
    there: impl FnOnce(&str) -> Option<String>,
    upload: impl FnOnce(&[u8], &str) -> Result<String, String>,
) -> Result<String, String> {
    let digest = tools
        .digest(triple, HostTool::CheckoutHelper)
        .map_err(unavailable)?;
    if let Some(path) = there(&digest) {
        return Ok(path);
    }
    let bytes = tools
        .read(triple, HostTool::CheckoutHelper)
        .map_err(unavailable)?;
    // Named for these bytes: an app update can have replaced the list since.
    upload(&bytes, &sha256_hex(&bytes))
}

#[tauri::command(async)]
pub(crate) async fn prepare_remote_git_checkout_helper(
    app: tauri::AppHandle,
    opts: crate::ssh::SshOptions,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || ensure(&app, &opts))
        .await
        .map_err(|error| unavailable(format!("provision task failed: {error}")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_exact_capability_contract() {
        let exact = crate::ssh::ExecResult {
            code: 0,
            stderr: String::new(),
            stdout: serde_json::json!({
                "schemaVersion": 1,
                "value": {"protocol": HELPER_PROTOCOL, "operations": HELPER_OPERATIONS}
            })
            .to_string(),
        };
        assert!(validate_capabilities(&exact).is_ok());
        assert!(validate_capabilities(&crate::ssh::ExecResult {
            // The pre-reconciliation helper advertised every operation but could not
            // decode ReconcileManagedClose. It must fail admission before use.
            stdout: exact
                .stdout
                .replace(HELPER_PROTOCOL, "dure-git-checkout-helper-v1"),
            ..exact
        })
        .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn only_the_exact_helper_already_there_needs_no_upload() {
        use sha2::{Digest, Sha256};
        let home = tempfile::tempdir().unwrap();
        let root = home
            .path()
            .join(".local/share/dure/remote-tools/dure-git-checkout-helper");
        std::fs::create_dir_all(&root).unwrap();
        let helper = "#!/bin/sh\nprintf 'answered %s\\n' \"$1\"\n";
        let digest = format!("{:x}", Sha256::digest(helper));
        let probe = || {
            std::process::Command::new("sh")
                .args(["-c", &installed_script(&digest)])
                .env("HOME", home.path())
                .output()
                .unwrap()
        };
        assert_eq!(probe().status.code(), Some(3));
        let exact = root.join(&digest);
        crate::fixture_executable::write_fixture_executable(&exact, helper);
        let found = probe();
        assert!(found.status.success());
        assert_eq!(
            String::from_utf8(found.stdout).unwrap(),
            format!("{}\nanswered capabilities-v1\n", exact.display())
        );
        std::fs::remove_file(&exact).unwrap();
        crate::fixture_executable::write_fixture_executable(&exact, "#!/bin/sh\nexit 0\n");
        assert_eq!(probe().status.code(), Some(3));
    }

    #[test]
    fn a_helper_already_there_needs_no_download_and_none_is_refused_without_one() {
        use crate::host_tools::tests as host_tools;
        let _alone = host_tools::alone();
        let (base, asked) = host_tools::release(vec![("503 Service Unavailable", Vec::new())]);
        let app = host_tools::app(base);
        // A stop that finds an earlier helper asks GitHub for nothing.
        let stop = choose(
            &app.tools,
            host_tools::TRIPLE,
            |_| Some("/earlier".into()),
            |_, _| panic!("nothing to upload"),
        );
        assert_eq!(stop.unwrap(), "/earlier");
        assert!(asked.lock().unwrap().is_empty());
        // A worktree removal has only this app's helper, so it says why not.
        let removal = choose(
            &app.tools,
            host_tools::TRIPLE,
            |_| None,
            |_, _| panic!("nothing to upload"),
        )
        .unwrap_err();
        assert!(removal.contains("host_tools_unreachable: "), "{removal}");
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_helper_is_named_for_its_own_bytes_when_an_update_replaces_the_list_meanwhile() {
        use crate::host_tools::tests as host_tools;
        let _alone = host_tools::alone();
        let programs: [(&str, &[u8]); 3] = [
            ("dure-git-checkout-helper", b"the updated helper"),
            ("hmux", b"the updated hmux"),
            ("hmux-runtime", b"the updated runtime"),
        ];
        let (base, _) = host_tools::release(vec![("200 OK", host_tools::archive(&programs))]);
        let app = host_tools::app(base);
        let path = choose(
            &app.tools,
            host_tools::TRIPLE,
            |_| {
                app.list("98.7.66", &programs);
                None
            },
            |bytes, digest| {
                assert_eq!(bytes, programs[0].1);
                Ok(digest.to_string())
            },
        );
        assert_eq!(path.unwrap(), sha256_hex(programs[0].1));
    }

    #[test]
    fn only_digests_name_an_earlier_helper() {
        let (new, old) = ("a1".repeat(32), "0f".repeat(32));
        let listing = format!("{new}\n.upload.A1b2C3\n{}\n$(id)\n{old}\n", "A1".repeat(32));
        assert_eq!(digests(&listing).collect::<Vec<_>>(), [&new, &old]);
    }

    #[test]
    fn derives_one_content_address_beside_the_private_upload() {
        assert_eq!(
            exact_path(
                "/home/dev/.local/share/dure/remote-tools/dure-git-checkout-helper/.upload.A1b2C3",
                "0123456789abcdef"
            )
            .unwrap(),
            "/home/dev/.local/share/dure/remote-tools/dure-git-checkout-helper/0123456789abcdef"
        );
    }
}
