//! `hmux session show|probe|snapshot` and `hmux current`: one exact session,
//! inspected without opening a terminal.

use crate::CliError;
use crate::session_list::{class_name, effective_lifecycle_name, lifecycle_name};
use crate::session_resolution::resolve_exact_session;
use base64::Engine as _;
use clap::Args;
use hmux_client::{
    HMUX_ENV, HMUX_SESSION_ID_ENV, HMUX_WORKSPACE_ID_ENV, LocalSessionCatalog,
    LocalSessionObserver, ObserverAttachOptions, SessionHealth, SessionInspection, SessionSelector,
    inspect_local_session,
};

#[derive(Args, Debug)]
pub(crate) struct ExactSessionArgs {
    pub(crate) session_id: String,

    /// Disambiguate the session by workspace id.
    #[arg(long)]
    pub(crate) workspace: Option<String>,
}

pub(crate) fn show(
    args: ExactSessionArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = resolve_exact_session(catalog, &args.session_id, args.workspace)?;
    print_inspection(
        &inspect_local_session(catalog, session.descriptor().clone()),
        json,
    )
}

pub(crate) fn probe(
    args: ExactSessionArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = resolve_exact_session(catalog, &args.session_id, args.workspace)?;
    let inspection = inspect_local_session(catalog, session.descriptor().clone());
    let ok = inspection.health == SessionHealth::Healthy;
    let status = health_name(inspection.health);
    let payload = serde_json::json!({
        "schemaVersion": 1,
        "ok": ok,
        "sessionId": inspection.session_id,
        "workspaceId": inspection.workspace_id,
        "runnerPrincipal": inspection.runner_principal,
        "runnerInstance": inspection.runner_instance,
        "channelEpoch": inspection.channel_epoch,
        "hostInstanceId": inspection.host_instance_id,
        "terminalEpoch": inspection.terminal_epoch,
        "status": status,
    });
    if json {
        cli_println!("{}", serde_json::to_string(&payload)?)?;
    } else {
        cli_println!("{status}")?;
    }
    if !ok {
        return Err(Box::new(CliError(format!(
            "Hmux session probe reported {status}"
        ))));
    }
    Ok(())
}

pub(crate) fn snapshot(
    args: ExactSessionArgs,
    catalog: &LocalSessionCatalog,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = resolve_exact_session(catalog, &args.session_id, args.workspace)?;
    let descriptor = session.descriptor().clone();
    let observer =
        LocalSessionObserver::connect_resolved(session, ObserverAttachOptions::default())?;
    let snapshot = observer.attachment().initial_snapshot.clone();
    observer.detach()?;
    let payload = serde_json::json!({
        "schemaVersion": 1,
        "sessionId": descriptor.session_id,
        "workspaceId": descriptor.workspace_id,
        "terminalEpoch": snapshot.terminal_epoch,
        "sequenceThrough": snapshot.sequence_through,
        "rows": snapshot.rows,
        "columns": snapshot.columns,
        "data": base64::engine::general_purpose::STANDARD.encode(snapshot.repaint_bytes),
        "alternateScreen": snapshot.alternate_screen,
        "cursorVisible": snapshot.cursor_visible,
        "truncated": snapshot.truncated,
        "agentIdentity": snapshot.agent_identity,
        "agentRuntimeState": snapshot.agent_runtime_state,
        "controllerInputPending": snapshot.controller_input_pending,
        "semanticIdleMs": snapshot.semantic_idle_ms,
    });
    cli_println!("{}", serde_json::to_string(&payload)?)?;
    Ok(())
}

pub(crate) fn current(
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = catalog.find(&current_session_selector()?)?;
    print_inspection(&inspect_local_session(catalog, session), json)
}

fn print_inspection(
    session: &SessionInspection,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        cli_println!("{}", serde_json::to_string_pretty(session)?)?;
    } else {
        cli_print!("{}", render_session(session))?;
    }
    Ok(())
}

fn current_session_selector() -> Result<SessionSelector, CliError> {
    current_session_selector_from(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
}

fn current_session_selector_from(
    mut environment: impl FnMut(&str) -> Option<String>,
) -> Result<SessionSelector, CliError> {
    if environment(HMUX_ENV).is_none() {
        return Err(CliError(
            "current is available only inside an Hmux-hosted provider".into(),
        ));
    }
    let session_id = environment(HMUX_SESSION_ID_ENV).ok_or_else(|| {
        CliError(
            "current Hmux provider has no HMUX_SESSION_ID; start or restore it with a current runtime"
                .into(),
        )
    })?;
    let workspace_id = environment(HMUX_WORKSPACE_ID_ENV).ok_or_else(|| {
        CliError(
            "current Hmux provider has no HMUX_WORKSPACE_ID; start or restore it with a current runtime"
                .into(),
        )
    })?;
    Ok(SessionSelector::new(session_id, Some(workspace_id)))
}

fn render_session(session: &SessionInspection) -> String {
    format!(
        concat!(
            "session: {}\n",
            "name: {}\n",
            "workspace: {}\n",
            "class: {}\n",
            "state: {}\n",
            "manifest state: {}\n",
            "health: {}\n",
            "provider: {}\n",
            "runtime host: {}\n",
            "host instance: {}\n",
            "terminal epoch: {}\n",
            "output sequence: {}\n",
            "controller input pending: {}\n",
            "host pid: {}\n",
            "provider pid: {}\n",
            "protocol: {}.{}-{}.{}\n",
            "capabilities: {}\n",
        ),
        session.session_id,
        session.session_name.as_deref().unwrap_or("-"),
        session.workspace_id,
        class_name(session.session_class),
        effective_lifecycle_name(session.effective_lifecycle),
        lifecycle_name(session.manifest_lifecycle),
        health_name(session.health),
        session.provider_id,
        session.runtime_host.as_deref().unwrap_or("local"),
        session.host_instance_id,
        session.terminal_epoch,
        session.output_seq,
        match session.controller_input_pending {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        },
        session.host_process.process_id,
        session.provider_process.process_id,
        session.supported_protocol.minimum.major,
        session.supported_protocol.minimum.minor,
        session.supported_protocol.maximum.major,
        session.supported_protocol.maximum.minor,
        session.capabilities.join(","),
    )
}

fn health_name(health: SessionHealth) -> &'static str {
    match health {
        SessionHealth::Healthy => "healthy",
        SessionHealth::StaleTransport => "stale_transport",
        SessionHealth::IncompatibleProtocol => "incompatible_protocol",
        SessionHealth::Exited => "exited",
        SessionHealth::GenerationChanged => "generation_changed",
        SessionHealth::Unprobed => "unprobed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command, SessionCommand};
    use clap::Parser;

    #[test]
    fn parses_bounded_probe_and_snapshot_without_attach() {
        let probe = Cli::try_parse_from([
            "hmux",
            "--json",
            "session",
            "probe",
            "session-1",
            "--workspace",
            "workspace-1",
        ])
        .unwrap();
        assert!(matches!(
            probe.command,
            Command::Session {
                command: SessionCommand::Probe(_)
            }
        ));

        let batch = Cli::try_parse_from([
            "hmux",
            "--json",
            "session",
            "probe-batch",
            "--targets-json",
            r#"[{"sessionId":"session-1","workspaceId":"workspace-1"}]"#,
            "--probe-budget-ms",
            "250",
        ])
        .unwrap();
        let Command::Session {
            command: SessionCommand::ProbeBatch(batch),
        } = batch.command
        else {
            panic!("expected exact session batch probe")
        };
        assert_eq!(batch.probe_budget_ms, 250);

        let snapshot = Cli::try_parse_from([
            "hmux",
            "--json",
            "session",
            "snapshot",
            "session-1",
            "--workspace",
            "workspace-1",
        ])
        .unwrap();
        assert!(matches!(
            snapshot.command,
            Command::Session {
                command: SessionCommand::Snapshot(_)
            }
        ));
    }

    #[test]
    fn current_uses_the_exact_host_scoped_environment_identity() {
        let selector = current_session_selector_from(|name| match name {
            HMUX_ENV => Some("1".into()),
            HMUX_SESSION_ID_ENV => Some("standalone-1".into()),
            HMUX_WORKSPACE_ID_ENV => Some("workspace-1".into()),
            _ => None,
        })
        .unwrap();

        assert_eq!(
            selector,
            SessionSelector::new("standalone-1", Some("workspace-1".into()))
        );
    }

    #[test]
    fn current_explains_legacy_providers_without_identity_environment() {
        let error =
            current_session_selector_from(|name| (name == HMUX_ENV).then_some("1".to_string()))
                .unwrap_err();

        assert!(error.to_string().contains(HMUX_SESSION_ID_ENV));
    }
}
