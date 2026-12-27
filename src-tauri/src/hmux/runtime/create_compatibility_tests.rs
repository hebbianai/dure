use super::*;
use crate::fixture_executable::{rewrite_fixture_executable, write_fixture_executable};
use std::os::unix::fs::symlink;

pub(super) const APP_CAPABILITIES: &[&str] = &[
    "managed_create_v6",
    "standalone_request_bound_create_v1",
    "agent_state_report_causality_v1",
];

// Host protocol compatibility alone proves neither creation nor report support.
pub(super) fn runtime_script(path: &Path, build_id: &str, capabilities: &[&str]) {
    let info = serde_json::json!({
        "schemaVersion": 1, "buildId": build_id,
        "protocol": {"minimum": "1.0", "maximum": "1.0"},
        "capabilities": capabilities,
    });
    write_fixture_executable(
        path,
        format!(
            "#!/bin/sh\n[ \"$1\" = hmux-build-info ] || exit 47\nprintf '%s' '{}'\n",
            info
        ),
    );
}

fn cli_script(path: &Path, build_id: &str) {
    let receipt = serde_json::json!({
        "schemaVersion": 2,
        "buildInfo": {
            "buildId": build_id, "source": "hmux_cli",
            "protocol": {"minimum": "1.0", "maximum": "1.0"},
        },
        "capabilities": [],
    });
    write_fixture_executable(
        path,
        format!(
            "#!/bin/sh\n[ \"$1 $2\" = 'capabilities --json' ] || exit 47\nprintf '%s' '{}'\n",
            receipt
        ),
    );
}

/// The app's two sidecars, named as they sit in the bundle.
fn bundled_pair(directory: &Path, runtime_build: &str, cli_build: &str) -> PathBuf {
    fs::create_dir_all(directory).unwrap();
    let runtime = directory.join(runtime_file_name());
    runtime_script(&runtime, runtime_build, APP_CAPABILITIES);
    cli_script(&directory.join(cli_file_name()), cli_build);
    runtime
}

/// The command links `install-hmux.sh` leaves in `~/.local/bin`.
fn command_links(root: &Path, directory: &Path) {
    fs::create_dir_all(directory).unwrap();
    for name in [cli_file_name(), runtime_file_name()] {
        symlink(root.join("current/bin").join(&name), directory.join(&name)).unwrap();
    }
}

fn install(root: &Path, build_id: &str, capabilities: &[&str]) -> PathBuf {
    super::tests::installed_build(root, build_id, true);
    let runtime = root
        .join("versions")
        .join(build_id)
        .join("bin")
        .join(runtime_file_name());
    runtime_script(&runtime, build_id, capabilities);
    symlink(Path::new("versions").join(build_id), root.join("current")).unwrap();
    runtime
}

#[test]
fn bundled_activation_upgrades_a_create_capable_current_without_causal_reports() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let old = install(
        &root,
        "create-only",
        &["managed_create_v6", "standalone_request_bound_create_v1"],
    );
    let old_bytes = fs::read(&old).unwrap();
    let source = temp.path().join("bundled");
    runtime_script(&source, "causal-build", APP_CAPABILITIES);

    let selected = activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).unwrap();
    assert_eq!(selected.build_id, "causal-build");
    assert_eq!(resolve_current_at(&root).unwrap().build_id, "causal-build");
    assert_eq!(previous_build_id_at(&root).as_deref(), Some("create-only"));
    assert_eq!(fs::read(old).unwrap(), old_bytes);
}

#[test]
fn bundled_activation_upgrades_a_protocol_compatible_but_create_incompatible_current() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let old = install(&root, "old-build", &[]);
    let old_bytes = fs::read(&old).unwrap();
    let source = temp.path().join("bundled");
    runtime_script(&source, "new-build", APP_CAPABILITIES);
    let selected = activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).unwrap();
    assert_eq!(selected.build_id, "new-build");
    assert_eq!(
        fs::read_link(root.join("current")).unwrap(),
        Path::new("versions/new-build")
    );
    assert_eq!(
        fs::read_link(root.join("previous")).unwrap(),
        Path::new("versions/old-build")
    );
    assert_eq!(fs::read(&old).unwrap(), old_bytes);
    assert!(root
        .join("versions/old-build/bin")
        .join(cli_file_name())
        .is_file());
}

/// A Mac that runs this app and is also provisioned over SSH by another
/// desktop. The SSH install owns `~/.local/bin/hmux`; the other desktop's
/// catalog, attach and gateway calls and a paired phone all run that command.
#[test]
fn bundled_activation_keeps_the_hmux_command_resolving() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    install(&root, "ssh-installed", &[]);
    let commands = temp.path().join("home/.local/bin");
    command_links(&root, &commands);
    let app = temp.path().join("Dure.app/Contents/MacOS");
    let source = bundled_pair(&app, "local-app", "local-app");

    let selected = activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).unwrap();

    assert_eq!(selected.build_id, "local-app");
    assert_eq!(resolve_current_at(&root).unwrap().build_id, "local-app");
    assert_eq!(
        fs::read(commands.join(cli_file_name())).expect("hmux still resolves"),
        fs::read(app.join(cli_file_name())).unwrap()
    );
    assert_eq!(
        fs::read(commands.join(runtime_file_name())).unwrap(),
        fs::read(&source).unwrap()
    );
    let metadata = read_install_metadata_at(&root.join("versions/local-app"), "local-app").unwrap();
    assert_eq!(metadata.activation_source.as_deref(), Some("local_bundled"));
    assert_eq!(metadata.cli_available, Some(true));
    // Still the app's own copy, so pairing keeps choosing the bundled CLI.
    assert_eq!(resolve_independent_cli_at(&root).unwrap(), None);
}

#[test]
fn a_bundled_cli_from_another_build_is_not_published() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    install(&root, "ssh-installed", &[]);
    let source = bundled_pair(&temp.path().join("app"), "local-app", "stale-cli");

    activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).unwrap();

    assert_eq!(resolve_current_at(&root).unwrap().build_id, "local-app");
    assert_eq!(version_cli_at(&root, "local-app").unwrap(), None);
    let metadata = read_install_metadata_at(&root.join("versions/local-app"), "local-app").unwrap();
    assert_eq!(metadata.cli_available, Some(false));
}

#[test]
#[ignore = "run pnpm test:hmux-create-runtime-compatibility"]
fn native_terminal_creation_upgrades_legacy_current_before_request_bound_create() {
    let state = PathBuf::from(std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").unwrap());
    let root = install_root().unwrap();
    let discovery = PathBuf::from(std::env::var_os("HMUX_DISCOVERY_ROOT").unwrap());
    assert!(root.starts_with(&state) && discovery.starts_with(&state));
    assert!(
        !root.exists(),
        "fixture must start with an empty installation"
    );
    let old = install(&root, "legacy-create", &[]);
    if let Some(legacy) = std::env::var_os("DURE_QA_LEGACY_HMUX_RUNTIME") {
        let info = inspect_runtime_at(Path::new(&legacy), BUILD_INFO_TIMEOUT).unwrap();
        let version = root.join("versions/legacy-create");
        let mut metadata: InstallMetadata =
            serde_json::from_slice(&fs::read(version.join("install.json")).unwrap()).unwrap();
        metadata.build_id = info.build_id.clone();
        fs::write(
            version.join("install.json"),
            serde_json::to_vec(&metadata).unwrap(),
        )
        .unwrap();
        fs::copy(legacy, &old).unwrap();
        fs::rename(&version, root.join("versions").join(&info.build_id)).unwrap();
        replace_version_link(&root, "current", &info.build_id).unwrap();
    }
    let old = resolve_current_at(&root).unwrap();
    let old_bytes = fs::read(&old.runtime).unwrap();
    let old_metadata = fs::read(
        old.runtime
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("install.json"),
    )
    .unwrap();
    let app = tauri::test::mock_app();
    let manager = super::super::HmuxManager::default();
    let created = manager
        .create_standalone_command(
            app.handle(),
            state.to_str().unwrap().into(),
            24,
            80,
            vec![
                "/bin/sh".into(),
                "-c".into(),
                "printf terminal-create-ready; exec /bin/cat".into(),
            ],
            hmux_client::TerminalEnvironment::default(),
        )
        .expect("the same desktop terminal creation must succeed with a legacy current installed");
    let catalog = hmux_client::LocalSessionCatalog::new(&discovery);
    let session = catalog
        .open(&hmux_client::SessionSelector::new(
            &created.session_id,
            Some(created.workspace_id.clone()),
        ))
        .unwrap();
    assert_eq!(
        hmux_client::probe_local_session_exact(&catalog, session.descriptor()),
        hmux_client::SessionProbeStatus::Healthy
    );
    assert_ne!(resolve_current_at(&root).unwrap().build_id, old.build_id);
    assert_eq!(previous_build_id_at(&root), Some(old.build_id));
    assert_eq!(fs::read(&old.runtime).unwrap(), old_bytes);
    assert_eq!(
        fs::read(
            old.runtime
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("install.json")
        )
        .unwrap(),
        old_metadata
    );
    manager
        .terminate_standalone_session(
            &created.session_id,
            &created.workspace_id,
            Duration::from_secs(3),
        )
        .unwrap();
    create_managed_with_current_grammar(&root, &discovery, &state);
    println!(
        "legacy-current terminal create: healthy; old artifact preserved; exact session stopped"
    );
}

/// A compatible runtime the user installed keeps `current` (the `hmux`
/// command and SSH peers use it), but this app's sessions run its own build.
#[test]
fn compatible_independent_current_is_preserved_while_the_app_runs_its_own_build() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let current = install(&root, "independent-newer", APP_CAPABILITIES);
    let before = fs::read(&current).unwrap();
    let source = temp.path().join("bundled");
    runtime_script(&source, "bundled-older", APP_CAPABILITIES);

    let selected = ensure_current_build_from(&root, Some(&source), BUILD_INFO_TIMEOUT).unwrap();

    assert_eq!(selected.build_id, "bundled-older");
    assert!(selected.runtime.starts_with(root.join("versions/bundled-older")));
    assert_eq!(resolve_current_at(&root).unwrap().build_id, "independent-newer");
    assert_eq!(fs::read(current).unwrap(), before);
    assert!(!root.join("previous").exists());
}

fn mark_app_activated(root: &Path, build_id: &str) {
    let path = root.join("versions").join(build_id).join("install.json");
    let mut metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    metadata["activationSource"] = serde_json::json!("local_bundled");
    fs::write(path, serde_json::to_vec(&metadata).unwrap()).unwrap();
}

/// A runtime an earlier app version activated from its own bundle still
/// supports every session capability. A newer app must not keep running it:
/// its Host lacks every fix since, and rehosts and recoveries would carry the
/// stale binary forward.
#[test]
fn a_newer_app_replaces_the_runtime_an_older_app_activated() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let old = install(&root, "app-0.2.26", APP_CAPABILITIES);
    mark_app_activated(&root, "app-0.2.26");
    let old_bytes = fs::read(&old).unwrap();
    let source = temp.path().join("bundled");
    runtime_script(&source, "app-0.2.63", APP_CAPABILITIES);

    let selected = ensure_current_build_from(&root, Some(&source), BUILD_INFO_TIMEOUT).unwrap();

    assert_eq!(selected.build_id, "app-0.2.63");
    assert_eq!(resolve_current_at(&root).unwrap().build_id, "app-0.2.63");
    assert_eq!(previous_build_id_at(&root).as_deref(), Some("app-0.2.26"));
    // Hosts still running the old build keep their executable.
    assert_eq!(fs::read(old).unwrap(), old_bytes);
    // The app copied it in this process, and the next call starts it.
    rewrite_fixture_executable(&selected.runtime);
    // Once current is this build, it is selected as is.
    let again = ensure_current_build_from(&root, Some(&source), BUILD_INFO_TIMEOUT).unwrap();
    assert_eq!(again.runtime, selected.runtime);
}

#[test]
fn without_a_bundled_runtime_the_installed_current_is_used() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let current = install(&root, "installed", APP_CAPABILITIES);

    let selected = ensure_current_build_from(&root, None, BUILD_INFO_TIMEOUT).unwrap();

    assert_eq!(selected.runtime, current);
}

#[test]
fn incompatible_bundle_cannot_replace_an_installed_runtime() {
    for capabilities in [
        vec![],
        vec!["managed_create_v6"],
        vec!["standalone_request_bound_create_v1"],
        vec!["managed_create_v6", "standalone_request_bound_create_v1"],
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("install");
        install(&root, "old-build", &[]);
        let source = temp.path().join("bundled");
        runtime_script(&source, "incomplete-bundle", &capabilities);
        assert!(activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).is_err());
        assert_eq!(resolve_current_at(&root).unwrap().build_id, "old-build");
        assert!(!root.join("versions/incomplete-bundle").exists());
    }
}

#[test]
fn installed_runtime_identity_mismatch_is_not_repaired_as_a_version_upgrade() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let current = install(&root, "recorded-build", &[]);
    runtime_script(&current, "different-build", &[]);
    let source = temp.path().join("bundled");
    runtime_script(&source, "new-build", APP_CAPABILITIES);
    assert!(activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).is_err());
    assert_eq!(
        fs::read_link(root.join("current")).unwrap(),
        Path::new("versions/recorded-build")
    );
    assert!(!root.join("versions/new-build").exists());
}

fn create_managed_with_current_grammar(root: &Path, discovery: &Path, cwd: &Path) {
    use hmux_client::{
        AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, AgentStateReportCausality,
        AgentStateReportOutcome, ManagedAgentStateReporter, ManagedAttachRequest,
        ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest,
        PermissionMode, ProviderStateEnvironment, ReportWait,
    };
    let selected = resolve_current_at(root).unwrap();
    let request = ManagedCreateRequest::new(
        "schema-managed-create",
        "schema-managed-session",
        "schema-workspace",
        "test-provider",
        PermissionMode::Default,
        cwd,
        vec!["/bin/sh".into(), "-c".into(), "exec /bin/cat".into()],
        24,
        80,
    )
    .unwrap()
    .with_provider_state_environment(
        ProviderStateEnvironment::from_mutations(
            Default::default(),
            ["TEST_PROVIDER_STATE".into()].into(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        format!(
            "managed_create_v{}",
            serde_json::to_value(&request).unwrap()["schemaVersion"]
        ),
        hmux_client::MANAGED_CREATE_CAPABILITY
    );
    let created = ManagedSessionCreator::new(&selected.runtime)
        .with_discovery_root(discovery)
        .create(request)
        .unwrap();
    let descriptor = created.session().descriptor();
    assert!(descriptor
        .capabilities
        .iter()
        .any(|value| value == "agent_state_report_causality_v1"));
    // A provider adapter's causal startup report, through the selected
    // runtime's state-report broker as the Host-side reporters send it.
    let report = AgentStateReport {
        progress: None,
        identity_only: false,
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::None,
        turn_completed: false,
        turn_completion_id: None,
        causality: Some(AgentStateReportCausality {
            sequence: 1,
            work_id: None,
        }),
        working_ttl_ms: None,
        conversation_identity: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        approval_request: None,
        question_request: None,
        turn_failure: None,
        resolved_startup_gate: None,
        compacting: None,
        compaction_pending: false,
    };
    let applied = ManagedAgentStateReporter::new(&selected.runtime, cwd, ReportWait::Patient)
        .with_discovery_root(discovery)
        .report_agent_state_for_fence(
            ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id).unwrap(),
            report,
            descriptor.fence().unwrap(),
        )
        .expect("the selected runtime must accept a causal startup report");
    assert_eq!(applied, AgentStateReportOutcome::Applied);
    let observer = hmux_client::LocalSessionObserver::connect_resolved(
        created.session().clone(),
        hmux_client::ObserverAttachOptions::default(),
    )
    .unwrap();
    let state = observer
        .attachment()
        .initial_snapshot
        .agent_runtime_state
        .as_ref()
        .unwrap();
    assert_eq!(state.source, hmux_client::AgentRuntimeStateSource::ProviderEvent);
    assert_eq!(state.activity, hmux_client::AgentRuntimeActivity::Waiting);
    assert_eq!(state.terminal_epoch, descriptor.terminal_epoch);
    observer.detach().unwrap();
    let stop = ManagedStopRequest::new(
        "schema-managed-stop",
        &descriptor.session_id,
        &descriptor.workspace_id,
    )
    .unwrap()
    .with_expected_fence(
        &descriptor.runner_principal,
        &descriptor.runner_instance,
        descriptor.channel_epoch.parse().unwrap(),
        &descriptor.host_instance_id,
        &descriptor.terminal_epoch,
    )
    .unwrap();
    ManagedSessionStopper::new(&selected.runtime, cwd)
        .with_discovery_root(discovery)
        .stop(stop)
        .unwrap();
    println!("managed create and causal report: applied at Host; exact session stopped");
}

#[test]
fn malformed_runtime_receipt_preserves_current_and_does_not_publish_a_bundle() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let current = install(&root, "old-build", &[]);
    write_fixture_executable(&current, "#!/bin/sh\nprintf not-json\n");
    let source = temp.path().join("bundle");
    runtime_script(&source, "new-build", APP_CAPABILITIES);
    assert!(activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).is_err());
    assert_eq!(resolve_current_at(&root).unwrap().build_id, "old-build");
    assert!(!root.join("versions/new-build").exists());
}

#[test]
fn incompatible_existing_bundle_version_is_never_overwritten_or_activated() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    install(&root, "old-build", &[]);
    super::tests::installed_build(&root, "new-build", false);
    let retained = root
        .join("versions/new-build/bin")
        .join(runtime_file_name());
    runtime_script(&retained, "new-build", &[]);
    let before = fs::read(&retained).unwrap();
    let source = temp.path().join("bundle");
    runtime_script(&source, "new-build", APP_CAPABILITIES);
    assert!(activate_bundled_runtime_at(&root, &source, BUILD_INFO_TIMEOUT).is_err());
    assert_eq!(resolve_current_at(&root).unwrap().build_id, "old-build");
    assert_eq!(fs::read(retained).unwrap(), before);
}
