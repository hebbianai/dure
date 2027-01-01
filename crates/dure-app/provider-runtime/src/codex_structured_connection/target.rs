use super::*;

const MAX_TARGET_LOGIN_PROBE_BYTES: u64 = 1024 * 1024;

/// Runs Codex App Server's own `account/read` login check against the
/// credential environment a start or a switch would use, before the start is
/// recorded (#3532) or the running Chat is stopped (#2816).
/// Refuses (retaining the source) when Codex confirms the target is signed out
/// or running on a different home; inconclusive probe errors fall through to
/// the normal target launch path.
/// Returns true only for a positive answer. An inconclusive probe still
/// allows a named login, but cannot nominate a different one.
pub async fn confirm_target_login(
    executable: &Path,
    environment: &hmux_client::ProviderStateEnvironment,
    expected_home: Option<&Path>,
    within: std::time::Duration,
) -> Result<bool, Error> {
    probe_target(executable, environment, expected_home, within, None).await
}

pub async fn probe_target(
    executable: &Path,
    environment: &hmux_client::ProviderStateEnvironment,
    expected_home: Option<&Path>,
    within: std::time::Duration,
    mut models: Option<&mut Vec<serde_json::Value>>,
) -> Result<bool, Error> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let path = hebbian_bounded_process::person_launch::search_path();
    let Ok(command) = dure_provider_adapter::program_files::command(executable, path.as_deref())
    else {
        return Ok(false);
    };
    let mut command = tokio::process::Command::from(command);
    command
        .args(["app-server", "-c", "features.plugins=false"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::provider_executable::apply_provider_environment(&mut command, environment);
    let Ok(mut child) = command.spawn() else {
        return Ok(false);
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Ok(false);
    };

    let probe = async {
        let mut reader = BufReader::new(stdout.take(MAX_TARGET_LOGIN_PROBE_BYTES + 1));
        let mut remaining = MAX_TARGET_LOGIN_PROBE_BYTES;
        let init = serde_json::json!({
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "dure",
                    "title": "Dure",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "capabilities": {
                    "experimentalApi": models.is_some(),
                    "requestAttestation": false,
                },
            },
        });
        let mut payload = init.to_string();
        payload.push('\n');
        if stdin.write_all(payload.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
            return Ok(false);
        }
        let mut initialized_seen = false;
        loop {
            let mut line = Vec::new();
            let Ok(size) = reader.read_until(b'\n', &mut line).await else {
                return Ok(false);
            };
            if size == 0 {
                return Ok(false);
            }
            let Some(next_remaining) = remaining.checked_sub(size as u64) else {
                return Ok(false);
            };
            remaining = next_remaining;
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(&line) else {
                continue;
            };
            if !initialized_seen && message.get("id") == Some(&serde_json::json!(1)) {
                let Some(result) = message.get("result") else {
                    return Ok(false);
                };
                if expected_home.is_some_and(|expected| !runs_in(result, expected)) {
                    return Err(runs_on_another_home().retaining_source());
                }
                initialized_seen = true;
                let follow_up = format!(
                    "{}\n{}\n",
                    serde_json::json!({ "method": "initialized", "params": {} }),
                    serde_json::json!({
                        "id": 2,
                        "method": "account/read",
                        "params": { "refreshToken": false },
                    }),
                );
                if stdin.write_all(follow_up.as_bytes()).await.is_err()
                    || stdin.flush().await.is_err()
                {
                    return Ok(false);
                }
            } else if initialized_seen && message.get("id") == Some(&serde_json::json!(2)) {
                let Some(account) = message.get("result") else {
                    return Ok(false);
                };
                if !dure_provider_adapter::codex_account_confirmed(account) {
                    return Err(signed_out().retaining_source());
                }
                if let Some(models) = models.take() {
                    let Ok(rows) = crate::provider_model_catalog::codex_models(
                        &mut stdin,
                        &mut reader,
                        remaining,
                        3,
                    )
                    .await
                    else {
                        return Ok(false);
                    };
                    *models = rows;
                }
                return Ok(true);
            }
        }
    };

    let result = tokio::time::timeout(within, probe)
        .await
        .unwrap_or(Ok(false));
    drop(stdin);
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}

/// npm installs Codex as a script, which Windows starts only through Node.
#[cfg(all(windows, test))]
#[tokio::test]
async fn npms_codex_answers_for_the_login_it_would_start_with() {
    let temp = tempfile::tempdir().unwrap();
    let script = temp.path().join("node_modules/@openai/codex/bin/codex.js");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    let answers = r#"
require("readline").createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method } = JSON.parse(line);
  if (method === "initialize") console.log(JSON.stringify({ id, result: { codexHome: process.env.CODEX_HOME } }));
  if (method === "account/read") console.log(JSON.stringify({ id, result: { account: { type: "chatgpt" } } }));
});
"#;
    std::fs::write(&script, answers).unwrap();
    let environment =
        hmux_client::ProviderStateEnvironment::new(std::collections::BTreeMap::from([(
            "CODEX_HOME".to_owned(),
            temp.path().to_string_lossy().into_owned(),
        )]))
        .unwrap();
    assert!(
        confirm_target_login(
            &script,
            &environment,
            Some(temp.path()),
            std::time::Duration::from_secs(30),
        )
        .await
        .unwrap()
    );
}

#[cfg(all(unix, test))]
#[tokio::test]
async fn provider_choice_reads_models_on_the_server_that_checked_the_login_home() {
    use crate::fixture_executable::write_fixture_executable;
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("fixture");
    let script = r#"#!/bin/sh
read -r init
printf '{"id":1,"result":{"codexHome":"%s"}}\n' "$CODEX_HOME"
read -r notification
read -r account
case "$account" in *account/read*) ;; *) exit 1;; esac
echo '{"id":2,"result":{"account":{"type":"chatgpt"}}}'
read -r models
case "$models" in *model/list*) ;; *) exit 2;; esac
echo '{"id":3,"result":{"data":[{"model":"fixture-model"}]}}'
"#;
    write_fixture_executable(&program, script);
    let env = hmux_client::ProviderStateEnvironment::new(std::collections::BTreeMap::from([(
        "CODEX_HOME".to_owned(),
        temp.path().to_string_lossy().into_owned(),
    )]))
    .unwrap();
    let mut models = Vec::new();
    assert!(
        probe_target(
            &program,
            &env,
            Some(temp.path()),
            SWITCH_LOGIN_PROBE,
            Some(&mut models)
        )
        .await
        .unwrap()
    );
    assert_eq!(models[0]["value"], "fixture-model");
}
