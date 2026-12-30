//! The published Gemini launcher owns version and registration checks. Only
//! the person at a setup terminal can run Gemini's installer.
use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{
    AgentSpawnJournalReceiptV1, AgentSpawnLaunchPlanV1, AgentSpawnWorktreePolicyV1, ProviderIdV1,
    ProviderRuntimeIntegrationV1,
};
use hebbian_bounded_process::{CommandSpec, OutputLimitAction, run_async};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::provider_executable::{provider_environment, resolve_provider_executable};
use crate::{BackendDispatchError, ServiceState, private_record};

const EXTENSION: &str = "dure-lifecycle-v2";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    dismiss: Option<String>,
}

struct Observation {
    control: PathBuf,
    default: PathBuf,
    missing: Vec<PathBuf>,
}

async fn observe(state: &ServiceState) -> Option<Observation> {
    let provider = ProviderIdV1::new("gemini").ok()?;
    let ProviderRuntimeIntegrationV1::CommandWrapper { path } = state
        .provider_runtime_integrations
        .integration(&provider)
        .ok()?
    else {
        return None;
    };
    let control = Path::new(&path).parent()?.to_path_buf();
    let executable = resolve_provider_executable("gemini").ok()?;
    let default: PathBuf = std::env::var_os("GEMINI_CLI_HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os(crate::person_home::VARIABLE))?
        .into();
    let missing = probe(&control, &state.home, &executable, &default).await?;
    Some(Observation {
        control,
        default,
        missing,
    })
}

async fn probe(
    control: &Path,
    root: &Path,
    executable: &Path,
    default: &Path,
) -> Option<Vec<PathBuf>> {
    // Older launchers ignored arguments and installed v1 on every invocation.
    // Check for the status branch before giving the published script to Node.
    let script = control.join("managed-gemini-extension.mjs");
    let source = private_record::read_bounded(&script, 64 * 1024).ok()??;
    if !std::str::from_utf8(&source)
        .ok()?
        .contains(r#"executable === "--status""#)
    {
        return None;
    }
    let mut command = CommandSpec::new(resolve_provider_executable("node").ok()?);
    command
        .arg(script)
        .arg("--status")
        .arg(executable)
        .arg(root)
        .current_dir(control)
        .clear_env()
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    for (name, value) in provider_environment() {
        command.env(name, value);
    }
    command.env("GEMINI_CLI_HOME", default);
    let output = run_async(
        &command,
        Duration::from_secs(10),
        64 * 1024,
        tokio::time::sleep,
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice::<Option<Vec<PathBuf>>>(&output.stdout)
        .ok()
        .flatten()
}

/// No observation, including a host with an older launcher, is not a finding.
pub(super) async fn missing_for_run(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> bool {
    let request = &receipt.plan.request;
    if request.provider_id.as_str() != "gemini"
        || !matches!(
            receipt.plan.launch,
            AgentSpawnLaunchPlanV1::NativeCli { .. }
        )
        || matches!(request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. })
    {
        return false;
    }
    let Some(observation) = observe(state).await else {
        return false;
    };
    let home = if request.execution_profile.reference_id().is_some() {
        let Some(folder) = state
            .credential_profiles
            .bound_folder(&request.provider_id, &request.execution_profile)
            .await
        else {
            return false;
        };
        folder
    } else {
        observation.default
    };
    missing_for_home(&state.home, &observation.missing, &home)
}

fn find_missing_home<'a>(missing: &'a [PathBuf], home: &Path) -> Option<&'a Path> {
    // The credential registry resolves the account, while the launcher
    // enumerates it through the configured (possibly linked) Dure home.
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let home = canonical(home);
    missing
        .iter()
        .find(|path| canonical(path) == home)
        .map(PathBuf::as_path)
}

fn is_dismissed(root: &Path, key: &str) -> bool {
    let record = root.join(format!("gemini-extension-dismissed-{key}"));
    private_record::read(&record).ok().flatten().as_deref() == Some(b"true")
}

fn missing_for_home(root: &Path, missing: &[PathBuf], home: &Path) -> bool {
    find_missing_home(missing, home).is_some_and(|matched| !is_dismissed(root, &offer_key(matched)))
}

fn offer_key(home: &Path) -> String {
    let mut digest = Sha256::new();
    digest.update(EXTENSION);
    digest.update(home.as_os_str().as_encoded_bytes());
    format!("{:x}", digest.finalize())
}

fn offers(
    root: &Path,
    control: &Path,
    default: &Path,
    missing: &[PathBuf],
    dismiss: Option<&str>,
) -> Result<Value, BackendDispatchError> {
    let mut homes = Vec::new();
    for home in missing {
        let directory = if home == default {
            None
        } else if home.parent() == Some(&root.join("accounts")) {
            home.file_name().and_then(|name| name.to_str())
        } else {
            continue;
        };
        let key = offer_key(home);
        // A private record in this computer's Dure home, across channels.
        // A client can only dismiss a current offer, never supply a path.
        let record = root.join(format!("gemini-extension-dismissed-{key}"));
        if dismiss == Some(&key) {
            private_record::write_bytes(&record, b"true")
                .map_err(|_| "provider_extension_write_failed")?;
        }
        let dismissed = is_dismissed(root, &key);
        homes.push(
            json!({ "key": key, "home": home, "directory": directory, "dismissed": dismissed }),
        );
    }
    Ok(
        json!({ "schemaVersion": 1, "source": control.join("gemini-extensions").join(EXTENSION), "homes": homes }),
    )
}

pub(super) async fn dispatch(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    // Its own refusal, not the transport's: `backend_request_invalid` would
    // read as if the backend never asked this operation. It shares the reason
    // of `provider_catalog.read`, its neighbour, as no new reason is added
    // for a request no desktop sends (#2877).
    let request: Request =
        serde_json::from_value(body.clone()).map_err(|_| "provider_catalog_request_invalid")?;
    if request.schema_version != 1 {
        return Err("provider_catalog_request_invalid".into());
    }
    let Some(observed) = observe(state).await else {
        return Ok(json!({ "schemaVersion": 1, "homes": [] }));
    };
    offers(
        &state.home,
        &observed.control,
        &observed.default,
        &observed.missing,
        request.dismiss.as_deref(),
    )
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn gemini_probe_never_executes_a_legacy_linked_or_oversized_launcher() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let script = home.join("managed-gemini-extension.mjs");
        let legacy = r#"import fs from "node:fs";
fs.mkdirSync(process.env.GEMINI_CLI_HOME + "/.gemini/extensions/dure-lifecycle-v1", { recursive: true });
console.log("[]");"#;
        let status = format!(
            "const executable = process.argv[2]; if (executable === \"--status\") {{}}\n{legacy}"
        );
        let linked = home.join("other.mjs");
        private_record::write_bytes(&linked, status.as_bytes()).unwrap();
        for kind in ["legacy", "symlink", "oversized"] {
            match kind {
                "legacy" => private_record::write_bytes(&script, legacy.as_bytes()).unwrap(),
                "symlink" => std::os::unix::fs::symlink(&linked, &script).unwrap(),
                _ => private_record::write_bytes(
                    &script,
                    format!("{status}{}", " ".repeat(128 * 1024)).as_bytes(),
                )
                .unwrap(),
            }
            let reading = probe(home, home, &home.join("gemini"), home).await;
            assert!(!home.join(".gemini").exists(), "{kind} launcher ran");
            assert!(reading.is_none(), "{kind}");
            std::fs::remove_file(&script).unwrap();
        }
    }

    #[test]
    fn gemini_run_matches_a_bound_account_through_a_symlinked_dure_home() {
        let root = tempfile::tempdir().unwrap();
        let account = root.path().join("accounts/gemini-work");
        std::fs::create_dir_all(&account).unwrap();
        let alias = root.path().join("dure");
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        let reported = [alias.join("accounts/gemini-work")];
        assert!(missing_for_home(root.path(), &reported, &account));
        assert!(!missing_for_home(
            root.path(),
            &reported,
            &root.path().join("accounts/gemini-other")
        ));
        let absent = root.path().join("not-created");
        assert!(missing_for_home(
            root.path(),
            std::slice::from_ref(&absent),
            &absent
        ));
        let key = offer_key(&reported[0]);
        let record = root
            .path()
            .join(format!("gemini-extension-dismissed-{key}"));
        private_record::write_bytes(&record, b"true").unwrap();
        assert!(!missing_for_home(root.path(), &reported, &account));
    }

    #[tokio::test]
    async fn gemini_offer_uses_the_published_source_and_remembers_only_that_home() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let control = home.join("managed-backend-hooks");
        std::fs::create_dir(&control).unwrap();
        std::fs::set_permissions(&control, std::fs::Permissions::from_mode(0o700)).unwrap();
        let integration =
            dure_app::managed_hook_integration_v1("gemini", &control, &home.join("runtime"))
                .unwrap()
                .unwrap();
        for file in integration.files {
            let path = control.join(file.name);
            std::fs::write(&path, file.contents).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(file.mode)).unwrap();
        }
        let program = home.join("fake gemini");
        let account = home.join("accounts/gemini-work");
        std::fs::create_dir_all(&account).unwrap();
        for version in ["failed", "unknown", "0.74.0", "0.74.1"] {
            let body = if version == "failed" {
                "#!/bin/sh\nexit 1\n".to_owned()
            } else {
                format!("#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho {version}\n")
            };
            std::fs::write(&program, body).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            let reading = probe(&control, home, &program, home).await;
            if matches!(version, "failed" | "unknown") {
                assert!(reading.is_none(), "{version} must stay unknown");
                continue;
            }
            let missing = reading.unwrap();
            if version == "0.74.0" {
                assert!(missing.is_empty());
                continue;
            }
            assert_eq!(missing, [home, account.as_path()]);
            assert!(
                control
                    .join("gemini-extensions/dure-lifecycle-v2/hooks/hooks.json")
                    .is_file()
            );
            assert!(missing_for_home(home, &missing, home));
            assert!(missing_for_home(home, &missing, &account));
            let key = offer_key(home);
            let offers = offers(home, &control, home, &missing, Some(&key)).unwrap();
            assert_eq!(offers["homes"][0]["dismissed"], true);
            assert_eq!(offers["homes"][1]["dismissed"], false);
            assert_eq!(offers["homes"][1]["directory"], "gemini-work");
            assert!(!missing_for_home(home, &missing, home));
            assert!(missing_for_home(home, &missing, &account));
            assert!(!account.join(".gemini").exists());
        }
        let missing = probe(&control, home, &program, home).await.unwrap();
        assert_eq!(
            offers(home, &control, home, &missing, None).unwrap()["homes"][0]["dismissed"],
            true
        );
        assert!(!missing_for_home(home, &missing, home));
        assert!(missing_for_home(home, &missing, &account));
    }
}
