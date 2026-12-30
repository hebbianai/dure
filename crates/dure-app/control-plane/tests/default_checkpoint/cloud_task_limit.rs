use super::*;
use base64::Engine as _;

const LIMIT: &str = "Error: thread/start failed: gRPC failed; request outcome may be unknown: RpcStatus { code: 8, .. } (code -32000)";
const THREAD: &str =
    r#"echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'"#;
const TURN: &str = r#"echo '{"type":"turn.started"}'"#;
const FAILED: &str =
    "Codex Cloud could not finish the turn. Check the thread in Codex before retrying.";
const FULL: &str = "Codex Cloud can't take more tasks on this login right now.";

struct Cloud {
    root: tempfile::TempDir,
    backend: Descriptor,
}

impl Drop for Cloud {
    fn drop(&mut self) {
        backend_request(
            self.root.path(),
            &self.backend,
            "backend.shutdown",
            &[],
            shutdown_body(&self.backend),
        );
        assert_service_locks_stably_released(self.root.path());
    }
}

impl Cloud {
    fn new() -> Self {
        let temporary = tempfile::tempdir_in("/tmp").unwrap();
        let root = temporary.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        write_provider_runtime_integration_fixture(root);
        write_fixture_executable(
            root.join("providers/codex"),
            r#"#!/bin/sh
case "$1" in
    --version) echo codex-cli 0.179.0; exit 0 ;;
    app-server)
        read -r init
        printf '{"id":1,"result":{"codexHome":"%s"}}\n' "$CODEX_HOME"
        read -r notification
        read -r account
        case "$account" in *account/read*) ;; *) exit 1;; esac
        echo '{"id":2,"result":{"account":{"type":"chatgpt"}}}'
        ;;
    exec) cat >/dev/null; echo "$CODEX_HOME" >> "$HOME/starts"; . "$HOME/scenario" ;;
    *) exit 1 ;;
esac
"#,
        );
        let hmux = write_session_query_fixture(root);
        let project = project_catalog_fixture_repository(root);
        run_fixture_git(
            &project,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/owner/fixture",
            ],
        );
        run_fixture_git(
            &project,
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        );
        run_fixture_git(
            &project,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let profiles = output_with_recovery(&mut cli_command(
            root,
            &hmux,
            &["profiles", "list", "--json"],
        ));
        assert!(profiles.status.success(), "{profiles:?}");
        let backend = read_descriptor(root);
        let registration =
            register_project_cli(root, &hmux, "fixture", "Fixture", project.to_str());
        assert!(registration.status.success(), "{registration:?}");
        Self {
            root: temporary,
            backend,
        }
    }

    fn request(&self, operation: &str, cap: &str, body: Value) -> Value {
        let answer = backend_request(self.root.path(), &self.backend, operation, &[cap], body);
        assert!(answer["result"].is_object(), "{answer}");
        answer["result"].clone()
    }

    fn start(&self, key: &str, login: &Value, scenario: &str) -> Value {
        self.start_for(key, login, scenario, None)
    }

    fn start_for(&self, key: &str, login: &Value, scenario: &str, lead: Option<&Value>) -> Value {
        fs::write(self.root.path().join("scenario"), scenario).unwrap();
        let mut body = json!({
            "schemaVersion": 1, "idempotencyKey": key, "note": "Check the task",
            "providerId": "codex", "executionProfile": login, "worktree": {"kind":"cloud"},
            "place": {"kind":"project","projectId":"fixture"},
        });
        if let Some(agent) = lead {
            body["parentClaim"] = json!({ "agentId": agent });
        }
        let result = self.request("agent_spawn.start", "agent_spawn.cloud.v1", body);
        result["receipt"].clone()
    }

    fn place(&self, key: &str, login: &Value, fixed: bool) -> Value {
        self.request(
            "agent_spawn.choose_place",
            "agent_spawn.choose_place.v1",
            json!({
                "schemaVersion": 1, "idempotencyKey": key, "providerId": "codex",
                "executionProfile": login, "accountFixed": fixed,
                "place": {"kind":"project","projectId":"fixture"},
            }),
        )["destination"]
            .clone()
    }

    fn register(&self, id: &str) -> Value {
        let directory = format!("codex-{id}");
        let path = self.root.path().join("accounts").join(&directory);
        dure_private_files::create_private_folders(&path).unwrap();
        let result = self.request(
            "provider_credential_profile.register",
            "provider_credential_profile.register",
            json!({"schemaVersion":1,"providerId":"codex","referenceId":id,"profileDirectoryName":directory}),
        );
        let claims = json!({"https://api.openai.com/auth":{"chatgpt_plan_type":"plus","chatgpt_user_id":id}});
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
        write_owner_file(
            &path.join("auth.json"),
            json!({"tokens":{"account_id":id,
            "id_token":format!("header.{encoded}.signature")}})
            .to_string()
            .as_bytes(),
        );
        result["profile"].clone()
    }
}

#[test]
fn only_a_thread_start_with_status_eight_reports_the_task_limit() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let login = json!({"kind":"provider_default"});
    for (key, message) in [
        ("internal", LIMIT.replace("code: 8", "code: 13")),
        ("unavailable", LIMIT.replace("code: 8", "code: 14")),
        ("prefix", LIMIT.replace("code: 8", "code: 80")),
        (
            "bare",
            "Error: thread/start failed: gRPC failed (code -32000)".into(),
        ),
        ("resume", LIMIT.replace("thread/start", "thread/resume")),
        ("rpc", LIMIT.replace("-32000", "-32001")),
        (
            "nested",
            LIMIT.replace("code: 8", "code: 13, message: code: 8"),
        ),
    ] {
        let receipt = cloud.start(key, &login, &format!("echo '{message}' >&2; exit 1"));
        assert_eq!(
            receipt["recovery"]["error_code"], "cloud_start_refused",
            "{receipt}"
        );
        assert_eq!(
            receipt["recovery"]["error_detail"],
            message.strip_prefix("Error: ").unwrap()
        );
    }

    let receipt = cloud.start(
        "thread",
        &login,
        &format!("{THREAD}\necho '{LIMIT}' >&2; exit 1"),
    );
    assert_eq!(receipt["recovery"]["error_detail"], FAILED);
    assert!(
        cloud
            .place("thread", &login, false)
            .get("refused")
            .is_none()
    );

    let receipt = cloud.start(
        "turn",
        &login,
        &format!(
            r#"{THREAD}
{TURN}
echo '{LIMIT}' >&2
echo '{{"type":"turn.failed","error":{{"message":"{LIMIT}"}}}}'
exit 1"#
        ),
    );
    assert_eq!(receipt["state"], "succeeded", "{receipt}");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let url = format!("sqlite://{}", cloud.backend.database_path.display());
        let mut db = SqliteConnection::connect(&url).await.unwrap();
        let message = async {
            loop {
                let message: Option<String> = sqlx::query_scalar(
                    "SELECT json_extract(body_json,'$.message') FROM agent_timeline_rows
                     JOIN agent_interaction_sessions USING(interaction_session_id)
                     WHERE agent_id = ? AND json_extract(body_json,'$.code') = 'cloud_turn_failed'",
                )
                .bind(receipt["plan"]["agentId"].as_str().unwrap())
                .fetch_optional(&mut db)
                .await
                .unwrap();
                if let Some(message) = message {
                    return message;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let recorded = tokio::time::timeout(Duration::from_secs(5), message)
            .await
            .unwrap();
        assert_eq!(recorded, FAILED);
    });

    let receipt = cloud.start("limit", &login, &format!("echo '{LIMIT}' >&2; exit 1"));
    assert_eq!(receipt["recovery"]["error_code"], "cloud_task_limit");
    assert!(
        receipt["recovery"]["error_detail"]
            .as_str()
            .unwrap()
            .starts_with(FULL)
    );
    assert_eq!(
        cloud.place("limit", &login, false)["refused"]["code"],
        "cloud_task_limit"
    );
}

#[test]
fn a_refused_start_keeps_only_the_last_nonempty_line_that_fits_the_receipt() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let login = json!({"kind":"provider_default"});
    let exact = "한".repeat(341) + "!";
    for (key, output, expected) in [
        ("empty", "".into(), Value::Null),
        (
            "spaces",
            r"Error:   try  later  \n".into(),
            json!("  try  later  "),
        ),
        ("blank", r"\nError: \n".into(), Value::Null),
        (
            "clean",
            r"first\n\033[31mError: <b>no</b>  room\033[0m\007\r\n \n\033[0m\n".into(),
            json!("<b>no</b>  room"),
        ),
        (
            "late",
            format!("{}\nError: last", "x".repeat(9100)),
            json!("last"),
        ),
        ("exact", exact.clone(), json!(exact)),
        ("cut", format!("{exact}!"), json!("한".repeat(340) + "…")),
        ("long", "x".repeat(10000), json!("x".repeat(1021) + "…")),
    ] {
        let receipt = cloud.start(key, &login, &format!("printf '%b' '{output}' >&2; exit 1"));
        assert_eq!(
            receipt["recovery"]["error_code"], "cloud_start_refused",
            "{key}"
        );
        assert_eq!(receipt["recovery"]["error_detail"], expected, "{key}");
        let place = cloud.place(key, &login, true);
        assert_eq!(place["refused"]["code"], "cloud_start_refused");
        assert_eq!(place["refused"]["detail"], expected);
        assert!(place["refused"].get("alternative").is_none());
    }
}

/// Everything the backend keeps under `folder`, as raw bytes.
fn kept(folder: &Path, all: &mut Vec<u8>) {
    for entry in fs::read_dir(folder).unwrap().flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            kept(&entry.path(), all);
        } else if kind.is_file() && entry.file_name() != "scenario" {
            // A journal file can go while this reads.
            all.extend(fs::read(entry.path()).unwrap_or_default());
        }
    }
}

#[test]
fn a_refused_starts_line_is_masked_before_anything_keeps_it() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let login = json!({"kind":"provider_default"});
    let key = ["sk-", "a1B2c3D4e5F6g7H8i9J0k1L2"].concat();
    let shown = "the proxy refused [redacted] for this  project";
    let lead = cloud.start(
        "lead",
        &login,
        &format!("{THREAD}\n{TURN}\necho '{{\"type\":\"turn.completed\"}}'"),
    );
    assert_eq!(lead["state"], "succeeded", "{lead}");

    let refusal = format!("echo 'Error: the proxy refused {key} for this  project' >&2; exit 1");
    let receipt = cloud.start_for("child", &login, &refusal, Some(&lead["plan"]["agentId"]));
    // The phone's answer to a start carries this receipt.
    assert_eq!(receipt["recovery"]["error_code"], "cloud_start_refused");
    assert_eq!(receipt["recovery"]["error_detail"], shown);
    let place = cloud.place("child", &login, true);
    assert_eq!(place["refused"]["detail"], shown);

    // The conversation has the line, and the lead hears it in its sentence.
    let heard = format!("Codex Cloud didn't start this task. Codex said: “{shown}”");
    let has = |all: &[u8], text: &str| all.windows(text.len()).any(|at| at == text.as_bytes());
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut all = Vec::new();
        kept(cloud.root.path(), &mut all);
        assert!(!has(&all, &key));
        if has(&all, &format!("\"message\":\"{shown}\"")) && has(&all, &heard) {
            break;
        }
        assert!(Instant::now() < deadline, "the lead never heard of it");
        thread::sleep(Duration::from_millis(500));
    }
}

#[test]
fn an_unknown_failure_without_exit_proof_keeps_the_turn_guidance() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let login = json!({"kind":"provider_default"});
    for (key, end) in [
        ("zero", "exit 0".to_owned()),
        ("signal", "kill -TERM $$".into()),
        ("named", format!("{THREAD}\nexit 1")),
        (
            "event",
            r#"echo '{"type":"error","message":"unknown"}'; exit 1"#.into(),
        ),
    ] {
        let receipt = cloud.start(key, &login, &format!("echo 'Error: refused' >&2; {end}"));
        assert_eq!(
            receipt["recovery"]["error_code"], "cloud_turn_failed",
            "{key}"
        );
        assert_eq!(receipt["recovery"]["error_detail"], FAILED);
        assert!(cloud.place(key, &login, true).get("refused").is_none());
    }
}

#[test]
fn only_complete_status_lines_count_even_after_the_stderr_prefix() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let login = json!({"kind":"provider_default"});
    let late = format!("printf '%9000s\\n' '' >&2; printf '%s' '{LIMIT}' >&2; exit 1");
    let receipt = cloud.start("late", &login, &late);
    assert_eq!(receipt["recovery"]["error_code"], "cloud_task_limit");
}

#[test]
fn extra_closing_braces_do_not_identify_the_limit() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let malformed = LIMIT.replace(".. }", ".. } another status }");
    let receipt = cloud.start(
        "malformed",
        &json!({"kind":"provider_default"}),
        &format!("echo '{malformed}' >&2; exit 1"),
    );
    assert_eq!(receipt["recovery"]["error_code"], "cloud_start_refused");
}

#[test]
fn a_cooling_default_refuses_preview_with_a_wire_code_and_spares_registered_logins() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let default = json!({"kind":"provider_default"});
    let receipt = cloud.start("default", &default, &format!("echo '{LIMIT}' >&2; exit 1"));
    assert_eq!(receipt["recovery"]["error_code"], "cloud_task_limit");
    let registered = cloud.register("fresh");
    let preview = |key: &str, login: Value| {
        backend_request(
            cloud.root.path(),
            &cloud.backend,
            "agent_spawn.preview",
            &["agent_spawn.preview.v2", "agent_spawn.cloud.v1"],
            json!({
                "schemaVersion":1, "idempotencyKey":key, "agentName":key, "projectId":"fixture",
                "providerId":"codex", "executionProfile":login, "worktree":{"kind":"cloud"},
                "promptDigest": dure_app::AgentSpawnPromptDigestV1::sha256("Check the task")
            }),
        )
    };
    let other = preview(
        "registered",
        json!({"kind":"credential_reference","reference_id":"fresh",
        "credential_generation":registered["credentialGeneration"]}),
    );
    assert!(other["result"]["receipt"].is_object(), "{other}");
    let answer = preview("cooling", default);
    let error = &answer["error"];
    assert_eq!(error["code"], "cloud_task_limit", "{answer}");
    assert_eq!(error["message"], FULL);
    assert_eq!(error["details"]["disposition"], "terminal");
    assert_eq!(error["details"].get("alternative"), Some(&Value::Null));
}

#[test]
fn a_follow_up_without_proof_of_rejection_remains_unconfirmed() {
    let _lock = process_fixture_lock();
    for end in ["exit 0", "kill -TERM $$"] {
        let cloud = Cloud::new();
        let receipt = cloud.start(
            "first",
            &json!({"kind":"provider_default"}),
            &format!("echo '{LIMIT}' >&2; exit 1"),
        );
        let inspected = cloud.request(
            "agent_conversation.inspect",
            "agent_conversation.inspect",
            json!({"schemaVersion":1, "agentId":receipt["plan"]["agentId"]}),
        );
        let binding = &inspected["binding"];
        fs::write(
            cloud.root.path().join("scenario"),
            format!("echo '{LIMIT}' >&2; {end}"),
        )
        .unwrap();
        let answer = backend_request(
            cloud.root.path(),
            &cloud.backend,
            "agent_conversation.start_turn",
            &["agent_conversation.start_turn"],
            json!({"schemaVersion":1, "interactionSessionId":binding["interactionSessionId"],
                "runtime":binding["runtime"],"turnId":"follow-up", "clientMessageId":"next",
                "input":"Check again", "requestedAtMs":receipt["updatedAtMs"]}),
        );
        assert_eq!(
            answer["error"]["details"]["providerCode"],
            dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
            "{end}: {answer}"
        );
    }
}

#[test]
fn a_diagnostic_without_a_failing_exit_does_not_prove_refusal() {
    let _lock = process_fixture_lock();
    let cloud = Cloud::new();
    let login = json!({"kind":"provider_default"});
    let receipt = cloud.start("unknown", &login, &format!("echo '{LIMIT}' >&2; exit 0"));
    assert_eq!(receipt["recovery"]["error_code"], "cloud_task_limit");
    assert!(
        cloud
            .place("unknown", &login, false)
            .get("refused")
            .is_none()
    );
}

fn with_room() -> (Cloud, [Value; 3]) {
    let cloud = Cloud::new();
    let ids = ["work", "home", "full"];
    let profiles = ids.map(|id| cloud.register(id));
    let login = |i: usize| {
        json!({"kind":"credential_reference","reference_id":ids[i],
        "credential_generation":profiles[i]["credentialGeneration"]})
    };
    let accounts: Vec<_> = profiles
        .iter()
        .zip(ids)
        .map(|(profile, name)| json!({"name":name,"profile":profile}))
        .collect();
    cloud.request(
        "provider_recovery.put",
        "account_recovery.v1",
        json!({
            "schemaVersion":1,"providerId":"codex","expectedRevision":0,"idempotencyKey":"enable",
            "enabled":true,"accounts":accounts,
        }),
    );
    for (i, id) in ids.iter().enumerate() {
        let receipt = cloud.start(
            id,
            &login(i),
            &format!("{THREAD}\n{TURN}\necho '{{\"type\":\"turn.completed\"}}'"),
        );
        assert_eq!(receipt["state"], "succeeded", "{receipt}");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let snapshots = ids.map(|id| {
        let used = if id == "full" { 98 } else { 10 };
        json!({"credentialId":id,"capturedAt":now,"attemptedAt":now,"error":null,
            "rateLimits":[{"limitId":"codex","usedPercent":used,"resetsAt":now+600,
                "usedPercentWeekly":used,"weeklyResetsAt":now+86400}]})
    });
    write_owner_file(
        &cloud.root.path().join("usage.new"),
        json!({"schemaVersion":1,"snapshots":snapshots})
            .to_string()
            .as_bytes(),
    );
    fs::rename(
        cloud.root.path().join("usage.new"),
        cloud.root.path().join("codex-usage-snapshots.json"),
    )
    .unwrap();
    let logins = [login(0), login(1), login(2)];
    (cloud, logins)
}

#[test]
fn an_unknown_refusal_does_not_pause_a_login_or_suggest_a_forbidden_one() {
    let _lock = process_fixture_lock();
    let (cloud, [work, _, _]) = with_room();
    let receipt = cloud.start("unknown", &work, "echo 'Error: unavailable' >&2; exit 1");
    let at = receipt["updatedAtMs"].as_i64().unwrap();
    let advice = || cloud.place("unknown", &work, true)["refused"]["alternative"].clone();
    assert_eq!(advice(), "home");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let store = SqliteDomainStore::open(&cloud.backend.database_path)
            .await
            .unwrap();
        let login = serde_json::from_value(work.clone()).unwrap();
        assert!(
            !store
                .codex_cloud_task_limited(&login, at + 1)
                .await
                .unwrap()
        );
    });
    let account = |id: &str| dure_app::ProjectAllowedAccountV1 {
        provider_id: dure_app::ProviderIdV1::new("codex").unwrap(),
        account_id: id.to_owned(),
        provider_identity: None,
    };
    let mut set = dure_app::ProjectAllowedAccountsRecordV1 {
        schema_version: 1,
        project_id: dure_app::ProjectIdV1::new("fixture").unwrap(),
        accounts: vec![account("work")],
        updated_at_ms: at,
    };
    dure_provider_profile::write_project_accounts(cloud.root.path(), &set).unwrap();
    assert_eq!(advice(), Value::Null);
    set.accounts.push(account("home"));
    dure_provider_profile::write_project_accounts(cloud.root.path(), &set).unwrap();
    assert_eq!(advice(), "home");
    dure_provider_profile::project_accounts::write_account_keep(
        cloud.root.path(),
        &dure_app::AccountKeepRecordV1 {
            schema_version: 1,
            account: account("home"),
            project_ids: vec![dure_app::ProjectIdV1::new("other").unwrap()],
            updated_at_ms: at,
        },
    )
    .unwrap();
    assert_eq!(advice(), Value::Null);
}

#[test]
fn the_next_task_uses_another_proven_login_but_a_fixed_account_only_gets_advice() {
    let _lock = process_fixture_lock();
    let (cloud, logins) = with_room();
    let login = |i: usize| logins[i].clone();
    let receipt = cloud.start("refused", &login(0), &format!("echo '{LIMIT}' >&2; exit 1"));
    let detail = receipt["recovery"]["error_detail"].as_str().unwrap();
    assert!(
        detail.contains(FULL) && detail.contains("home") && !detail.contains("full"),
        "{detail}"
    );
    let at = receipt["updatedAtMs"].as_i64().unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let store = SqliteDomainStore::open(&cloud.backend.database_path)
            .await
            .unwrap();
        let mut alias = login(0);
        alias["reference_id"] = json!("alias");
        let same = serde_json::from_value(alias).unwrap();
        let mut renewed = login(0);
        renewed["credential_generation"] = json!("new-login");
        let new = serde_json::from_value(renewed).unwrap();
        assert!(store.codex_cloud_task_limited(&same, at + 1).await.unwrap());
        assert!(!store.codex_cloud_task_limited(&new, at + 1).await.unwrap());
        assert!(
            !store
                .codex_cloud_task_limited(&same, at + 600_000)
                .await
                .unwrap()
        );
    });
    let next = cloud.place("new", &login(0), false);
    assert_eq!(next["executionProfile"], login(1), "{next}");
    assert_eq!(next["leftPercent"], 90);
    let repeated = cloud.place("refused", &login(0), true);
    assert_eq!(repeated["refused"]["alternative"], "home");
    let fixed = cloud.place("fixed", &login(0), true);
    assert_ne!(fixed.get("executionProfile"), Some(&login(1)));

    let preview = |choice: &str| {
        backend_request(
            cloud.root.path(),
            &cloud.backend,
            "agent_spawn.start",
            &[
                "agent_spawn.cloud.v1",
                "agent_spawn.account_choice.v2",
                "agent_spawn.account_choice.v3",
            ],
            json!({"schemaVersion":1, "idempotencyKey":choice, "providerId":"codex", "note":"Another task",
                "accountChoice":choice,"prepareOnly":true, "executionProfile":login(0), "worktree":{"kind":"cloud"},
                "place":{"kind":"project","projectId":"fixture"}}),
        )
    };
    let refused = preview("fixed");
    assert_eq!(refused["error"]["code"], "cloud_task_limit", "{refused}");
    assert_eq!(refused["error"]["details"]["alternative"], "home");
    let automatic = preview("automatic");
    assert_eq!(
        automatic["result"]["receipt"]["plan"]["request"]["executionProfile"],
        login(1),
        "{automatic}"
    );
    assert_eq!(
        fs::read_to_string(cloud.root.path().join("starts"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    let repeated = cloud.place("refused", &login(0), false);
    assert_eq!(repeated["refused"]["alternative"], "home");
    let second = cloud.start("second", &login(1), &format!("echo '{LIMIT}' >&2; exit 1"));
    assert_eq!(second["recovery"]["error_detail"], FULL);
    let blocked = preview("fixed");
    assert_eq!(blocked["error"]["code"], "cloud_task_limit");
    assert_eq!(
        blocked["error"]["details"].get("alternative"),
        Some(&Value::Null)
    );
    assert_eq!(cloud.place("later", &login(0), false)["kind"], "here");
}
