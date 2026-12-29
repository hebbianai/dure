use super::*;

#[derive(Clone)]
pub enum LaunchOutcome {
    Succeed,
    AdvancedAfterProviderPathExists {
        session_id: &'static str,
        launch_idempotency_key: &'static str,
        relative_path: &'static str,
    },
    Advanced {
        session_id: &'static str,
        launch_idempotency_key: &'static str,
    },
    Fail(&'static str),
    Reject(&'static str),
}

#[derive(Clone)]
pub struct FakeLauncher {
    pub(crate) outcomes: Arc<StdMutex<VecDeque<LaunchOutcome>>>,
    requests: Arc<StdMutex<Vec<WorkflowSessionLaunchRequestV1>>>,
    provider_state_environments: Arc<StdMutex<Vec<hmux_client::ProviderStateEnvironment>>>,
    presentation_predecessors:
        Arc<StdMutex<Vec<Option<hmux_client::PresentationCheckpointPredecessor>>>>,
}

impl FakeLauncher {
    pub(crate) fn new(outcomes: impl IntoIterator<Item = LaunchOutcome>) -> Self {
        Self {
            outcomes: Arc::new(StdMutex::new(outcomes.into_iter().collect())),
            requests: Arc::new(StdMutex::new(Vec::new())),
            provider_state_environments: Arc::new(StdMutex::new(Vec::new())),
            presentation_predecessors: Arc::new(StdMutex::new(Vec::new())),
        }
    }

    pub fn requests(&self) -> Vec<WorkflowSessionLaunchRequestV1> {
        self.requests.lock().unwrap().clone()
    }

    #[cfg(test)]
    pub(crate) fn provider_state_environments(&self) -> Vec<hmux_client::ProviderStateEnvironment> {
        self.provider_state_environments.lock().unwrap().clone()
    }

    #[cfg(test)]
    pub(crate) fn presentation_predecessors(
        &self,
    ) -> Vec<Option<hmux_client::PresentationCheckpointPredecessor>> {
        self.presentation_predecessors.lock().unwrap().clone()
    }
}

impl workflow_launch::CredentialAwareWorkflowSessionLauncher for FakeLauncher {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        provider_state_environment: hmux_client::ProviderStateEnvironment,
        presentation_predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        let outcome = self.outcomes.lock().unwrap().pop_front().unwrap();
        if let LaunchOutcome::AdvancedAfterProviderPathExists { relative_path, .. } = &outcome {
            let profile = provider_state_environment
                .values()
                .get("CODEX_HOME")
                .expect("credential launch must select CODEX_HOME");
            assert!(
                Path::new(profile).join(relative_path).exists(),
                "provider profile was not prepared before launch"
            );
        }
        self.provider_state_environments
            .lock()
            .unwrap()
            .push(provider_state_environment);
        self.presentation_predecessors
            .lock()
            .unwrap()
            .push(presentation_predecessor);
        self.requests.lock().unwrap().push(request.clone());
        Box::pin(async move {
            let (session_id, launch_idempotency_key) = match outcome {
                LaunchOutcome::Succeed => (request.session_id, request.launch_idempotency_key),
                LaunchOutcome::Advanced {
                    session_id,
                    launch_idempotency_key,
                }
                | LaunchOutcome::AdvancedAfterProviderPathExists {
                    session_id,
                    launch_idempotency_key,
                    ..
                } => (session_id.into(), launch_idempotency_key.into()),
                LaunchOutcome::Fail(code) => {
                    return Err(WorkflowSessionLaunchFailureV1::new(code).unwrap());
                }
                LaunchOutcome::Reject(code) => {
                    return Err(WorkflowSessionLaunchFailureV1::rejected(code).unwrap());
                }
            };
            Ok(WorkflowSessionLaunchReceiptV1 {
                launch_idempotency_key,
                session: WorkflowSessionGenerationV1 {
                    session_id,
                    workspace_id: request.workspace_id,
                    provider_id: request.provider_id,
                    runner_principal: "worker-runner".into(),
                    runner_instance: "worker-instance".into(),
                    channel_epoch: "2".into(),
                    host_instance_id: "worker-host".into(),
                    terminal_epoch: "worker-terminal".into(),
                },
            })
        })
    }
}

#[cfg(test)]
pub(crate) type AccountTrustCarry = (Option<PathBuf>, PathBuf);

/// The native preparer, counting each preparation and keeping the account and
/// folder of each carry of the person's trust.
#[cfg(test)]
pub(crate) struct CountingProfilePreparer {
    pub(crate) attempts: Arc<AtomicUsize>,
    pub(crate) carried: Arc<StdMutex<Vec<AccountTrustCarry>>>,
    pub(crate) launcher: FakeLauncher,
    pub(crate) delegate: provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer,
}

#[cfg(test)]
impl provider_credential_profile::ProviderCredentialProfileLaunchPreparer
    for CountingProfilePreparer
{
    fn prepare(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        provider_credential_profile::ProviderCredentialLaunchFailureV1,
    > {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        self.delegate.prepare(provider_id, directory)
    }

    fn carry_account_trust(
        &self,
        _provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        folder: &Path,
    ) -> Result<bool, &'static str> {
        let carry = (directory.map(Path::to_path_buf), folder.to_path_buf());
        self.carried.lock().unwrap().push(carry);
        assert!(self.launcher.requests().is_empty(), "before the launch");
        // The launch goes on without it.
        Err("workspace_trust_unavailable")
    }
}

/// Writes the record a provider keeps for one login under `home`, the
/// platform home of the fixture's host: in the registered profile directory
/// `directory`, or the provider's default place without one. The login signs
/// in to `organization` on `plan`, so recovery reads both as it would from
/// the provider; Codex keeps the plan as a claim of its stored ID token.
#[cfg(test)]
pub(crate) fn write_provider_login(
    home: &Path,
    provider: &str,
    directory: Option<&str>,
    organization: &str,
    plan: &str,
) {
    use base64::Engine as _;
    let profile = directory.map(|directory| home.join("accounts").join(directory));
    let (path, record) = match provider {
        "claude" => (
            profile
                .unwrap_or_else(|| home.to_path_buf())
                .join(".claude.json"),
            json!({"oauthAccount": {
                "accountUuid": format!("account-{}", directory.unwrap_or("default")),
                "organizationUuid": organization,
                "organizationName": format!("Organization {organization}"),
                "organizationType": plan,
            }}),
        ),
        "codex" => {
            let claims = json!({"https://api.openai.com/auth": {"chatgpt_plan_type": plan}});
            let token = format!(
                "header.{}.signature",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
            );
            (
                profile
                    .unwrap_or_else(|| home.join(".codex"))
                    .join("auth.json"),
                json!({"tokens": {"account_id": organization, "id_token": token}}),
            )
        }
        other => panic!("no login record for provider {other}"),
    };
    dure_private_files::create_private_folders(path.parent().unwrap()).unwrap();
    crate::private_record::write_bytes(&path, record.to_string().as_bytes()).unwrap();
}

/// Codex under `home` trusts `folder`, as after the person's own answer: a
/// start there meets no question.
pub(crate) fn trust_in_codex(home: &Path, folder: &Path) {
    use std::io::Write;
    let config = home.join(".codex/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let mut config = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(config)
        .unwrap();
    let folder = json!(dunce::canonicalize(folder).unwrap());
    writeln!(config, "[projects.{folder}]\ntrust_level = \"trusted\"").unwrap();
}

/// The same for Claude, whose record under `home` this writes anew.
#[cfg(test)]
pub(crate) fn trust_in_claude(home: &Path, folder: &Path) {
    let folder = dunce::canonicalize(folder).unwrap();
    let record = json!({"projects": {
        folder.to_str().unwrap().replace('\\', "/"): {"hasTrustDialogAccepted": true}
    }});
    fs::write(home.join(".claude.json"), record.to_string()).unwrap();
}

pub(crate) fn complete_fixture_managed_create(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    launch_idempotency_key: &str,
) {
    let ledger = reserve(
        &state.hmux_identity.discovery_root,
        &session.workspace_id,
        &session.session_id,
        launch_idempotency_key,
        &"cd".repeat(32),
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(prepared) = ledger else {
        panic!("fixture managed create must start prepared")
    };
    finish_create(
        state,
        session,
        launch_idempotency_key,
        HmuxPermissionMode::Default,
        prepared,
        202,
    );
}

#[cfg(test)]
pub(crate) fn complete_fixture_managed_rehost_create(
    state: &ServiceState,
    source: &WorkflowSessionGenerationV1,
    target: &WorkflowSessionGenerationV1,
    launch_idempotency_key: &str,
    permission_mode: HmuxPermissionMode,
) {
    let source_recipe = managed_rehost_recipe(
        &state.hmux_identity.discovery_root,
        &source.workspace_id,
        &source.session_id,
    )
    .unwrap()
    .expect("the source fixture must carry an exact rehost recipe");
    let target_request = ManagedCreateRequest::new(
        launch_idempotency_key,
        &target.session_id,
        &target.workspace_id,
        source_recipe.provider_id(),
        source_recipe.permission_mode(),
        source_recipe.provider_cwd(),
        vec!["fixture-provider".into()],
        source_recipe.initial_rows(),
        source_recipe.initial_columns(),
    )
    .unwrap()
    .with_required_managed_stop_request_version(
        source_recipe.required_managed_stop_request_version(),
    )
    .unwrap()
    .with_terminal_environment(source_recipe.terminal_environment().clone())
    .unwrap()
    .with_provider_state_environment(source_recipe.provider_state_environment().clone())
    .unwrap()
    .with_managed_rehost_recipe(source_recipe.rehost().clone())
    .unwrap()
    .with_terminal_default_colors_option(source_recipe.terminal_default_colors())
    .unwrap();
    let target_recipe = ManagedRehostSourceRecipe::from_create_request(&target_request)
        .unwrap()
        .expect("the target fixture must carry its retargeted rehost recipe");
    let target_recipe = serde_json::to_string(&target_recipe).unwrap();
    let ledger = reserve_with_rehost_recipe(
        &state.hmux_identity.discovery_root,
        &target.workspace_id,
        &target.session_id,
        launch_idempotency_key,
        &"ef".repeat(32),
        Some(&target_recipe),
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(prepared) = ledger else {
        panic!("fixture managed rehost create must start prepared")
    };
    finish_create(
        state,
        target,
        launch_idempotency_key,
        permission_mode,
        prepared,
        303,
    );
}

fn finish_create(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    launch_idempotency_key: &str,
    permission_mode: HmuxPermissionMode,
    mut prepared: hmux_client::recovery_journal::managed_create_ledger::ManagedCreateLedgerReservation,
    process_id: u32,
) {
    prepared.checkpoint_pre_spawn_absence().unwrap();
    prepared
        .mark_spawn_reserved(ProcessDescriptor {
            process_id,
            start_marker: format!("{}-process", session.host_instance_id),
        })
        .unwrap();
    prepared.release_with_barrier_proof().unwrap();
    let receipt = ManagedCreateReceipt::new(
        launch_idempotency_key,
        &session.session_id,
        &session.workspace_id,
        session.provider_id.as_str(),
        permission_mode,
        &state.hmux_identity.discovery_root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new(
            &session.runner_principal,
            &session.runner_instance,
            session.channel_epoch.parse().unwrap(),
            &session.host_instance_id,
            &session.terminal_epoch,
        )
        .unwrap(),
    )
    .unwrap();
    prepared
        .complete(serde_json::to_string(&receipt).unwrap())
        .unwrap();
}

#[cfg(test)]
pub(crate) async fn set_fixture_effective_launch(
    state: &ServiceState,
    dispatch_id: &DispatchIdV1,
    effective_launch_idempotency_key: Option<&str>,
) {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&state.descriptor.database_path),
    )
    .await
    .unwrap();
    let updated = sqlx::query(
        "UPDATE workflow_dispatch_launches SET effective_launch_idempotency_key = ?1 WHERE dispatch_id = ?2",
    )
    .bind(effective_launch_idempotency_key)
    .bind(dispatch_id.as_str())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(updated.rows_affected(), 1);
    pool.close().await;
}

#[cfg(test)]
pub(crate) async fn fixture_effective_launch(
    state: &ServiceState,
    dispatch_id: &str,
) -> Option<String> {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&state.descriptor.database_path),
    )
    .await
    .unwrap();
    let value = sqlx::query_scalar(
        "SELECT effective_launch_idempotency_key FROM workflow_dispatch_launches WHERE dispatch_id = ?1",
    )
    .bind(dispatch_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    pool.close().await;
    value
}

#[cfg(test)]
pub(crate) fn framed(value: &impl serde::Serialize) -> Vec<u8> {
    let payload = serde_json::to_vec(value).unwrap();
    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&payload);
    frame
}

#[cfg(test)]
pub(crate) fn decode_frames<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Vec<T> {
    let mut remaining = bytes;
    let mut decoded = Vec::new();
    while !remaining.is_empty() {
        let length = u32::from_be_bytes(remaining[..4].try_into().unwrap()) as usize;
        decoded.push(serde_json::from_slice(&remaining[4..4 + length]).unwrap());
        remaining = &remaining[4 + length..];
    }
    decoded
}

/// A fake `hmux-runtime` that answers a managed stop reconcile with the frame
/// in `reconcile` and a managed stop with the frame in `stopped`, appending one
/// `x` to `stop_calls` per stop. Each broker reads its whole request before it
/// answers: one that exits first breaks the client's request write, which reads
/// as an unknown stop outcome, so the stop runs again.
#[cfg(test)]
pub(crate) fn fake_stop_runtime_script(
    reconcile: &Path,
    stop_calls: &Path,
    stopped: &Path,
) -> String {
    let replies = fake_stop_runtime_replies(reconcile, stop_calls, stopped, stopped);
    format!("#!/bin/sh\n{replies}")
}

/// Records the request frames beside the call count. A rejected first
/// stop can be followed by a new request with a different fence.
#[cfg(test)]
pub(crate) fn fake_stop_runtime_replies(
    reconcile: &Path,
    stop_calls: &Path,
    first: &Path,
    later: &Path,
) -> String {
    format!(
        r#"case "$2" in
  {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND}) cat >/dev/null; exec cat '{reconcile}' ;;
  {MANAGED_STOP_BROKER_SUBCOMMAND})
    cat >> '{requests}'
    if [ -s '{calls}' ]; then reply='{later}'; else reply='{first}'; fi
    printf x >> '{calls}'
    exec cat "$reply" ;;
  *) exit 64 ;;
esac
"#,
        reconcile = reconcile.display(),
        requests = stop_calls.with_extension("requests").display(),
        calls = stop_calls.display(),
        first = first.display(),
        later = later.display(),
    )
}
