//! Resolving the exact session a command acts on, and the generation fence
//! that keeps it from acting on a replacement.

use crate::{CATALOG_CENSUS_BUDGET, CliError};
use hmux_client::{
    CatalogCensusWorker, LocalSession, LocalSessionCatalog, SessionClass, SessionDescriptor,
    SessionSelector, resolve_local_session_id_isolated, resolve_local_session_isolated,
};
use hmux_host::local_protocol::SessionFence;

pub(crate) const EXPECTED_FENCE_JSON_MAX_BYTES: usize = 4 * 1024;

pub(crate) fn resolve_standalone(
    catalog: &LocalSessionCatalog,
    identifier: &str,
) -> Result<LocalSession, Box<dyn std::error::Error>> {
    let worker = CatalogCensusWorker::new(crate::current_hmux_executable()?);
    require_standalone(resolve_local_session_isolated(
        catalog,
        &worker,
        identifier,
        CATALOG_CENSUS_BUDGET,
    )?)
}

pub(crate) fn resolve_exact_session(
    catalog: &LocalSessionCatalog,
    session_id: &str,
    workspace_id: Option<String>,
) -> Result<LocalSession, Box<dyn std::error::Error>> {
    match workspace_id {
        Some(workspace_id) => {
            Ok(catalog.open(&SessionSelector::new(session_id, Some(workspace_id)))?)
        }
        None => {
            let worker = CatalogCensusWorker::new(crate::current_hmux_executable()?);
            Ok(resolve_local_session_id_isolated(
                catalog,
                &worker,
                session_id,
                CATALOG_CENSUS_BUDGET,
            )?)
        }
    }
}

pub(crate) fn resolve_readable_session(
    catalog: &LocalSessionCatalog,
    identifier: &str,
    workspace_id: Option<String>,
) -> Result<LocalSession, Box<dyn std::error::Error>> {
    match workspace_id {
        Some(workspace_id) => {
            Ok(catalog
                .open_current_managed(&SessionSelector::new(identifier, Some(workspace_id)))?)
        }
        None => {
            let worker = CatalogCensusWorker::new(crate::current_hmux_executable()?);
            Ok(resolve_local_session_isolated(
                catalog,
                &worker,
                identifier,
                CATALOG_CENSUS_BUDGET,
            )?)
        }
    }
}

pub(crate) fn require_standalone(
    session: LocalSession,
) -> Result<LocalSession, Box<dyn std::error::Error>> {
    if session.descriptor().session_class != SessionClass::Standalone {
        return Err(Box::new(CliError(format!(
            "{} is a managed session; use its daemon-authorized attach path",
            session.descriptor().session_id
        ))));
    }
    Ok(session)
}

pub(crate) fn parse_expected_fence(raw: &str) -> Result<SessionFence, CliError> {
    if raw.len() > EXPECTED_FENCE_JSON_MAX_BYTES {
        return Err(CliError(
            "hmux_expected_generation_invalid: expected fence exceeds 4096 bytes".into(),
        ));
    }
    let fence: SessionFence = serde_json::from_str(raw).map_err(|error| {
        CliError(format!(
            "hmux_expected_generation_invalid: expected fence is not valid JSON ({error})"
        ))
    })?;
    if [
        fence.workspace_id.as_str(),
        fence.session_id.as_str(),
        fence.runner_principal.as_str(),
        fence.runner_instance.as_str(),
        fence.host_instance_id.as_str(),
        fence.terminal_epoch.as_str(),
    ]
    .into_iter()
    .any(str::is_empty)
    {
        return Err(CliError(
            "hmux_expected_generation_invalid: expected fence fields must not be empty".into(),
        ));
    }
    Ok(fence)
}

pub(crate) fn ensure_expected_fence(
    descriptor: &SessionDescriptor,
    expected: &SessionFence,
) -> Result<(), CliError> {
    if descriptor.matches_fence(expected) {
        return Ok(());
    }
    Err(CliError(
        "hmux_expected_generation_mismatch: refusing to mutate a replacement session".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_fence_json_requires_a_lossless_channel_epoch_string() {
        let canonical = r#"{"workspace_id":"workspace-1","session_id":"session-1","runner_principal":"runner-principal-1","runner_instance":"runner-instance-1","channel_epoch":"18446744073709551615","host_instance_id":"host-instance-1","terminal_epoch":"terminal-epoch-1"}"#;
        assert_eq!(
            parse_expected_fence(canonical).unwrap().channel_epoch,
            u64::MAX
        );

        let numeric = canonical.replace(
            r#""channel_epoch":"18446744073709551615""#,
            r#""channel_epoch":18446744073709551615"#,
        );
        assert!(parse_expected_fence(&numeric).is_err());
    }
}
