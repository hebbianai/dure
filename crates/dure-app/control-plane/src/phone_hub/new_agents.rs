//! The paired phone adapts New to the same Run owner as desktop and CLI.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use super::chats::BackendChats;
use crate::agent_start;
use crate::refusal_record::AskedStart;
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState};
use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, DomainStore, ProviderCredentialProfileStore,
    ProviderCredentialProfileV1, ProviderIdV1, ProviderLaunchPermissionOverrideV1,
    ProviderRecoverySignedOutV1, ProviderRecoveryStore,
};
use dure_hub_protocol::HubCatalog;
use dure_hub_protocol::agent_spawn::{Ask, CAPABILITY, Failure, MAX_ANSWER_BYTES, MAX_CHOICES};
use dure_phone_hub::agent_spawn::AgentSpawnBackend;
use dure_phone_hub::permission::{Asks, ENDED};
use serde_json::{Value, json};

/// Time limit for live provider sign-in checks when building the phone's
/// New-agent account list; if a provider CLI stalls, the list falls back to
/// what this host's stored records already say.
const NEW_AGENT_LOGIN_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct NewAgents {
    phones: Arc<BackendChats>,
}
impl NewAgents {
    pub(super) fn new(phones: Arc<BackendChats>) -> Self {
        Self { phones }
    }
}
impl AgentSpawnBackend for NewAgents {
    fn offered(&self) -> bool {
        self.phones.backend().is_ok()
            && crate::control_plane_capabilities()
                .iter()
                .any(|cap| cap == CAPABILITY)
    }
    fn request(
        &self,
        ask: Ask,
        mut body: Value,
        catalog: Option<HubCatalog>,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, Failure> {
        let permission = asks.permission();
        let operation = match ask {
            Ask::Start => "agent_spawn.start",
            Ask::Status => "agent_spawn.status",
            Ask::Offer => "projects.list",
        };
        self.phones
            .run_full(operation, within, asks, |state| async move {
                if !crate::control_plane_capabilities()
                    .iter()
                    .any(|cap| cap == CAPABILITY)
                {
                    return Err(BackendDispatchError::terminal(
                        "backend_expectation_mismatch",
                    ));
                }
                if permission
                    .as_ref()
                    .is_some_and(|permission| !permission.holds())
                {
                    return Err(
                        BackendDispatchError::terminal("phone_not_paired").with_message(ENDED)
                    );
                }
                match ask {
                    Ask::Start => {
                        // Construct the backend claim here. A phone supplies only
                        // the selected identity, never a session or bearer material.
                        if let Some(id) =
                            body.pointer("/parentClaim/agentId").and_then(Value::as_str)
                        {
                            let id = AgentIdV1::new(id).map_err(|_| {
                                BackendDispatchError::terminal("agent_spawn_request_invalid")
                            })?;
                            if state
                                .store
                                .agent(&id)
                                .await
                                .map_err(|error| BackendDispatchError::from(error.to_string()))?
                                .is_none()
                            {
                                return Err(BackendDispatchError::terminal(
                                    "agent_spawn_request_invalid",
                                ));
                            }
                            body["parentClaim"] = json!({ "agentId": id });
                        }
                        // No hub state lock is held across the Run. Its personal
                        // store can acquire the hub's workspace in the usual way.
                        let authority = BackendRequestAuthority {
                            backend_id: state.descriptor.backend_id.clone(),
                            generation: state.descriptor.generation.clone(),
                        };
                        let paired = || match &permission {
                            Some(permission) if !permission.holds() => {
                                Err(BackendDispatchError::terminal("phone_not_paired")
                                    .with_message(ENDED))
                            }
                            _ => Ok(()),
                        };
                        paired()?;
                        agent_start::end_refused(&state, &authority, &mut body).await?;
                        let place = agent_start::follow_choice(&state, &mut body).await;
                        // The checks can take a while.
                        paired()?;
                        let asked = AskedStart::of(agent_start::OPERATION, &body);
                        let mut answer = agent_start::start(
                            &state,
                            &authority,
                            agent_start::Source::Phone,
                            &body,
                        )
                        .await;
                        if let Some(asked) = asked {
                            asked.answered(&state, &answer);
                        }
                        if let Ok(answer) = &mut answer {
                            agent_start::tell_place(answer, place);
                            agent_start::tell_refusal(&state, answer).await;
                        }
                        answer
                    }
                    Ask::Status => {
                        let body = serde_json::from_value(body).map_err(|_| {
                            BackendDispatchError::terminal("agent_spawn_status_request_invalid")
                        })?;
                        let mut answer = crate::show_agent_spawn(&state, body)
                            .await
                            .map_err(BackendDispatchError::from)?;
                        agent_start::tell_refusal(&state, &mut answer).await;
                        Ok(answer)
                    }
                    Ask::Offer => offer(&state, body, catalog).await,
                }
            })
            .map_err(|error| Failure {
                code: error.code,
                message: error.message,
                details: error.details,
                disposition: serde_json::to_value(error.disposition)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "retry_same".into()),
            })
    }
}

fn offer_permissions(
    result: &mut Value,
    provider: &ProviderIdV1,
    saved: ProviderLaunchPermissionOverrideV1,
    checked: Option<bool>,
) {
    let mut permissions = dure_provider_adapter::native_provider_launch_overrides(provider);
    let mut approval = dure_provider_adapter::native_provider_command_approval(provider);
    if checked.is_none() {
        approval = "unknown";
    } else if checked == Some(false) {
        approval = "does_not_ask";
        permissions.retain(|mode| *mode == ProviderLaunchPermissionOverrideV1::RequireApprovals);
    }
    let mode = if permissions.contains(&saved) {
        saved
    } else {
        ProviderLaunchPermissionOverrideV1::RequireApprovals
    };
    if permissions.contains(&mode) {
        result["defaults"]["permissionOverride"] = json!(mode);
    }
    result["permissions"] = json!(permissions);
    result["commandApproval"] = json!(approval);
    result["commandApprovalSupported"] = json!(
        crate::control_plane_capabilities()
            .iter()
            .any(|cap| cap == crate::agent_spawn_api::COMMAND_APPROVAL)
    );
}

async fn offer(
    state: &ServiceState,
    body: Value,
    catalog: Option<HubCatalog>,
) -> Result<Value, BackendDispatchError> {
    let projects = crate::projects_catalog(state).await?;
    let mut result = json!({
        "schemaVersion": 1, "projects": [], "agents": [], "providers": [], "accounts": [],
        "models": [], "efforts": [], "permissions": [],
        "defaults": {}, "truncated": false,
    });
    let listed: Vec<_> = projects
        .projects()
        .take(MAX_CHOICES + 1)
        .map(|project| {
            json!({
                "projectId": project.projection().id, "name": project.projection().display_name,
                "pathHint": project.root().to_string_lossy(),
            })
        })
        .collect();
    result["projects"] = json!(listed);
    result["providers"] = json!(
        dure_provider_adapter::reviewed_native_provider_ids()
            .map(|provider| json!({
                "providerId": provider, "label": provider,
            }))
            .collect::<Vec<_>>()
    );
    if let Some(catalog) = catalog {
        let (agents, incomplete) = agents(state, &catalog).await?;
        result["agents"] = agents;
        result["truncated"] = json!(incomplete);
    }
    // Without a provider selection these defaults are inherited, as in Run.
    // No desktop frontend preferences or alternate defaults are consulted.
    if let Some(provider) = body["providerId"].as_str() {
        let provider = ProviderIdV1::new(provider)
            .map_err(|_| BackendDispatchError::terminal("agent_spawn_request_invalid"))?;
        let roots = (projects.projects().take(MAX_CHOICES))
            .map(|project| (project.projection().id.clone(), project.root().into()))
            .collect();
        let chosen = agent_start::chosen_projects(state, &provider, roots).await;
        if !chosen.is_empty() {
            result["cloudProjects"] = json!(chosen);
        }
        let defaults = state
            .store
            .provider_launch_defaults()
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let saved = ProviderLaunchPermissionOverrideV1::from_concrete(
            &defaults.resolve_permission_mode(&provider, None),
        );
        let checked = crate::agent_spawn_api::approval_available(&provider).await;
        offer_permissions(&mut result, &provider, saved, checked);
        let registered = state
            .store
            .provider_credential_profiles(&provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let names = state
            .store
            .provider_account_names(&provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let signed_out_reports = state
            .store
            .provider_recovery_signed_out(&provider)
            .await
            .unwrap_or_default();
        let chosen: Vec<_> = registered.iter().take(MAX_CHOICES).cloned().collect();
        let observed_by_generation = observe_accounts_for_offer(
            &state.credential_profiles,
            &provider,
            &chosen,
            signed_out_reports,
            crate::now_ms().unwrap_or_default(),
            NEW_AGENT_LOGIN_OBSERVATION_TIMEOUT,
        )
        .await;
        let mut accounts = vec![
            json!({"label": "Provider default", "executionProfile": {"kind": "provider_default"}}),
        ];
        let mut seen_accounts = BTreeSet::new();
        for profile in &chosen {
            if !seen_accounts.insert(&profile.credential_generation) {
                continue;
            }
            let label = agent_start::account_label(
                &names,
                &profile.reference_id,
                Some(&profile.credential_generation),
            );
            let observed = observed_by_generation.get(&profile.credential_generation);
            let is_signed_out = observed.is_some_and(|login| login.signed_in == Some(false));
            let signed_out_detail = is_signed_out
                .then(|| observed.and_then(|login| login.signed_out))
                .flatten();
            let login_expires_at_ms = (!is_signed_out)
                .then(|| observed.and_then(|login| login.login_expires_at_ms))
                .flatten();
            let usage = observed
                .and_then(|login| login.usage.as_ref())
                .and_then(|usage| usage.limiting_window())
                .map(|window| window.used_percent);
            let availability = if is_signed_out {
                "signed_out"
            } else if usage.is_some_and(|used| used >= 100.0) {
                "limit_reached"
            } else {
                "unknown"
            };
            let mut row = json!({"label": label, "executionProfile": {"kind":"credential_reference", "reference_id":profile.reference_id},
                "availability": availability, "usage":usage.map(|used|format!("{used:.0}%"))});
            if let Some(detail) = signed_out_detail {
                row["signedOut"] = json!(detail);
            }
            if let Some(expires_at_ms) = login_expires_at_ms {
                row["loginExpiresAtMs"] = json!(expires_at_ms);
            }
            accounts.push(row);
        }
        result["accounts"] = json!(accounts);
        if registered.len() > MAX_CHOICES {
            result["truncated"] = json!(true);
        }
        let mut request = json!({"schemaVersion":1,"providerId":provider});
        if let Some(reference) = body
            .pointer("/executionProfile/reference_id")
            .and_then(Value::as_str)
        {
            let profile = state
                .store
                .provider_credential_profile(&provider, reference)
                .await
                .map_err(|error| BackendDispatchError::from(error.to_string()))?
                .ok_or_else(|| {
                    BackendDispatchError::terminal("provider_credential_profile_unavailable")
                })?;
            // This locator stays inside the backend. The phone sees only the
            // registered reference and the public model projection below.
            request["credentialProfile"] = json!({"referenceId":reference,"profileDirectoryName":profile.profile_directory_name.as_str()});
        }
        {
            let catalog =
                crate::provider_model_catalog::read(request, &state.structured_runtimes).await?;
            let mut efforts = BTreeSet::new();
            let mut models = Vec::new();
            for model in catalog["models"]
                .as_array()
                .into_iter()
                .flatten()
                .take(MAX_CHOICES + 1)
            {
                if let Some(id) = model["value"].as_str() {
                    models
                        .push(json!({"id":id,"label":model["displayName"].as_str().unwrap_or(id)}));
                }
                for effort in model["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    efforts.insert(effort.to_owned());
                }
            }
            result["models"] = json!(models);
            result["efforts"] = json!(efforts);
        }
    }
    bound_offer(&mut result);
    Ok(result)
}

/// Work's existing catalog supplies current rows. Relations still come from
/// the backend's manager owner; an unreachable box is never treated as ended.
async fn agents(
    state: &ServiceState,
    catalog: &HubCatalog,
) -> Result<(Value, bool), BackendDispatchError> {
    let mut incomplete = catalog
        .unreachable
        .iter()
        .any(|row| row.box_id == super::THIS_BOX_ID);
    let mut identities = BTreeMap::new();
    for row in catalog
        .sessions
        .iter()
        .filter(|row| row.box_id == super::THIS_BOX_ID)
    {
        let id = match row
            .presentation
            .as_ref()
            .and_then(|shown| shown.agent_id.as_deref())
        {
            Some(id) => AgentIdV1::new(id).ok(),
            None => {
                crate::agent_runtime_session_lookup::session_agent(
                    state,
                    &row.session_id,
                    &row.workspace_id,
                )
                .await
            }
        };
        if let Some(id) = id {
            identities.insert(
                id,
                (
                    row.presentation
                        .as_ref()
                        .and_then(|shown| shown.project_id.clone()),
                    !matches!(row.lifecycle.as_str(), "ended" | "exited"),
                ),
            );
        }
        if identities.len() > MAX_CHOICES {
            incomplete = true;
            break;
        }
    }
    for row in catalog
        .chat_sessions
        .iter()
        .filter(|row| row.box_id == super::THIS_BOX_ID && row.runs_on.is_none())
    {
        if identities.len() > MAX_CHOICES {
            incomplete = true;
            break;
        }
        if let Ok(id) = AgentIdV1::new(&row.agent_id) {
            identities.insert(
                id,
                (
                    row.presentation
                        .as_ref()
                        .and_then(|shown| shown.project_id.clone()),
                    true,
                ),
            );
        }
    }
    let mut leads = BTreeSet::new();
    for id in identities.keys() {
        if let Some(manager) = crate::agent_manager::manager_of(&state.store, id).await? {
            leads.insert(manager);
        }
    }
    let mut agents = Vec::new();
    for (id, (project, current)) in identities.into_iter().take(MAX_CHOICES + 1) {
        if let Some(agent) = state
            .store
            .agent(&id)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?
        {
            let project = match project {
                Some(project) => Some(project),
                None => state
                    .store
                    .workspace(&agent.workspace_id)
                    .await
                    .map_err(|error| BackendDispatchError::from(error.to_string()))?
                    .map(|workspace| workspace.project_id.to_string()),
            };
            let name = state.phone_hub.agent_name(&state.store, agent).await;
            agents.push(json!({"agentId":id,"name":name,"projectId":project,"current":current,"leads":leads.contains(&id)}));
        }
    }
    Ok((json!(agents), incomplete))
}

/// Count bounds and an encoded-byte bound both apply. No identifier is cut.
fn bound_offer(offer: &mut Value) {
    const LISTS: [&str; 7] = [
        "projects",
        "agents",
        "providers",
        "accounts",
        "models",
        "efforts",
        "permissions",
    ];
    for key in LISTS {
        if let Some(list) = offer[key].as_array_mut() {
            if list.len() > MAX_CHOICES {
                list.truncate(MAX_CHOICES);
                offer["truncated"] = json!(true);
            }
        }
    }
    while serde_json::to_vec(offer).map_or(usize::MAX, |bytes| bytes.len())
        > MAX_ANSWER_BYTES - 1024
    {
        let key = LISTS
            .iter()
            .filter(|key| offer[**key].as_array().is_some_and(|list| !list.is_empty()))
            .max_by_key(|key| serde_json::to_vec(&offer[**key]).map_or(0, |bytes| bytes.len()));
        let Some(key) = key else {
            break;
        };
        offer[*key].as_array_mut().expect("list selected").pop();
        offer["truncated"] = json!(true);
    }
}

/// Observes registered logins for the New-agent account list within `timeout`.
/// If live provider sign-in checks do not answer in time, falls back to what
/// this host's stored usage records and Agent sign-out reports already say.
async fn observe_accounts_for_offer<S: ProviderCredentialProfileStore>(
    profiles: &crate::provider_credential_profile::ProviderCredentialProfileRegistry<S>,
    provider: &ProviderIdV1,
    chosen: &[ProviderCredentialProfileV1],
    signed_out_reports: Vec<ProviderRecoverySignedOutV1>,
    now_ms: i64,
    timeout: Duration,
) -> BTreeMap<String, crate::provider_login_observation::RegisteredLoginObservationV1> {
    if let Ok((observed_logins, _)) = tokio::time::timeout(
        timeout,
        profiles.observe_registered_logins_with_reports(
            provider,
            chosen,
            signed_out_reports.clone(),
            true,
            now_ms,
        ),
    )
    .await
    {
        return observed_logins
            .into_iter()
            .map(|login| (login.credential_generation.clone(), login))
            .collect();
    }
    let mut fallback = BTreeMap::new();
    for profile in chosen {
        if fallback.contains_key(&profile.credential_generation) {
            continue;
        }
        let execution = AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id.clone(),
            credential_generation: None,
        };
        let observed = profiles
            .observe_profile_login(provider, &execution, now_ms)
            .await;
        let mut entry = crate::provider_login_observation::RegisteredLoginObservationV1 {
            first_setup_open: None,
            credential_generation: profile.credential_generation.clone(),
            signed_in: observed.as_ref().and_then(|login| login.signed_in),
            signed_out: observed
                .as_ref()
                .filter(|login| login.signed_in == Some(false))
                .and_then(|login| login.signed_out),
            login_expires_at_ms: None,
            confirmed: false,
            renewed_at_ms: observed
                .as_ref()
                .and_then(|login| login.usage.captured_at_ms),
            usage: observed
                .as_ref()
                .map(|login| login.usage.clone())
                .filter(|usage| !usage.is_unknown()),
            organization: observed.and_then(|login| login.organization),
        };
        for report in &signed_out_reports {
            entry.apply_signed_out_report(report);
        }
        fallback.insert(profile.credential_generation.clone(), entry);
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_credential_profile::{
        NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialLaunchFailureV1,
        ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
        RegisterProviderCredentialProfileBodyV1,
    };
    use crate::provider_login_observation::{
        LoginSignedOutV1, ProviderLoginObservationV1, SignedOutObservation, StoredLoginV1,
    };
    use dure_app_sqlite::SqliteDomainStore;
    use hmux_client::ProviderStateEnvironment;
    use std::path::Path;
    use std::pin::Pin;

    #[test]
    fn approval_switch_capability_is_published() {
        assert!(
            crate::control_plane_capabilities()
                .contains(&"agent_spawn.command_approval.v1".to_owned())
        );
    }

    #[test]
    fn approval_offer_preserves_saved_choice_on_inconclusive_check() {
        use ProviderLaunchPermissionOverrideV1::*;
        for (answer, approval, mode) in [
            (None, "unknown", BypassApprovals),
            (Some(false), "does_not_ask", RequireApprovals),
            (Some(true), "asks", BypassApprovals),
        ] {
            let mut offer = json!({});
            offer_permissions(
                &mut offer,
                &ProviderIdV1::new("oh-my-pi").unwrap(),
                BypassApprovals,
                answer,
            );
            assert_eq!(offer["defaults"]["permissionOverride"], json!(mode));
            assert_eq!(offer["commandApproval"], approval);
            assert_eq!(
                offer["permissions"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(BypassApprovals)),
                answer != Some(false)
            );
        }
    }

    struct HangingSignInCheck {
        native: NativeProviderCredentialProfileLaunchPreparer,
    }

    impl ProviderCredentialProfileLaunchPreparer for HangingSignInCheck {
        fn prepare(
            &self,
            provider_id: &ProviderIdV1,
            directory: &Path,
        ) -> Result<
            dure_provider_profile::PreparedProviderProfileLaunch,
            ProviderCredentialLaunchFailureV1,
        > {
            self.native.prepare(provider_id, directory)
        }

        fn observe_login(
            &self,
            provider_id: &ProviderIdV1,
            directory: Option<&Path>,
            reference_ids: &[String],
            observed_at_ms: i64,
        ) -> ProviderLoginObservationV1 {
            self.native
                .observe_login(provider_id, directory, reference_ids, observed_at_ms)
        }

        fn stored_login<'a>(
            &'a self,
            _: &'a ProviderIdV1,
            _: &'a ProviderStateEnvironment,
        ) -> Pin<Box<dyn std::future::Future<Output = StoredLoginV1> + Send + 'a>> {
            Box::pin(async {
                StoredLoginV1 {
                    present: Some(true),
                    written_at_ms: None,
                    covers_every_store: false,
                }
            })
        }

        fn login_signed_in<'a>(
            &'a self,
            _: &'a ProviderIdV1,
            _: &'a ProviderStateEnvironment,
            _: i64,
        ) -> Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn new_agent_account_observation_falls_back_to_records_when_provider_check_hangs() {
        let root = tempfile::tempdir().unwrap();
        let dure_home = root.path().to_path_buf();
        dure_private_files::create_private_directory(&dure_home.join("accounts")).unwrap();
        dure_private_files::create_private_directory(&dure_home.join("accounts/claude-work"))
            .unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(dure_home.join("store.sqlite"))
                .await
                .unwrap(),
        );
        let service = ProviderCredentialProfileRegistry::with_launch_preparer(
            dure_home.clone(),
            store,
            Arc::new(HangingSignInCheck {
                native: NativeProviderCredentialProfileLaunchPreparer::new(
                    dure_home.clone(),
                    Some(dure_home),
                ),
            }),
        );
        let provider = ProviderIdV1::new("claude").unwrap();
        let profile = service
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "claude-work".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        let generation = profile.credential_generation.clone();
        let reports = vec![ProviderRecoverySignedOutV1 {
            profile: profile.clone(),
            signed_out_at_ms: 1_700_000_000_000,
        }];
        let observed = observe_accounts_for_offer(
            &service,
            &provider,
            &[profile],
            reports,
            1_700_000_060_000,
            Duration::from_millis(50),
        )
        .await;
        let work = observed.get(&generation).expect("work account");
        assert_eq!(work.signed_in, Some(false));
        assert_eq!(
            work.signed_out,
            Some(LoginSignedOutV1 {
                since_ms: Some(1_700_000_000_000),
                last_seen: Some(SignedOutObservation::LoginRefused),
            })
        );
    }

    #[test]
    fn oversized_choice_lists_are_bounded_and_report_the_omission() {
        let mut offer = json!({"schemaVersion":1,"truncated":false,
            "agents":(0..MAX_CHOICES + 2).map(|id| json!({"agentId":format!("agent-{id}"),"name":"x".repeat(8192)})).collect::<Vec<_>>(),
            "models":(0..MAX_CHOICES + 2).map(|id| json!({"id":format!("model-{id}")})).collect::<Vec<_>>()});
        bound_offer(&mut offer);
        assert_eq!(offer["truncated"], true);
        assert!(offer["agents"].as_array().unwrap().len() <= MAX_CHOICES);
        assert!(offer["models"].as_array().unwrap().len() <= MAX_CHOICES);
        assert!(serde_json::to_vec(&offer).unwrap().len() <= MAX_ANSWER_BYTES - 1024);
        assert_eq!(offer["agents"][0]["agentId"], "agent-0");
    }
}
