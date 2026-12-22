//! `hmux ls` / `hmux session list`: the bounded local catalog with liveness,
//! as a text table, a JSON array or a bounded catalog query document.

use crate::{CliError, SESSION_INSPECTION_WORKERS, resurrection};
use clap::Args;
use hmux_client::{
    CatalogCensusError, CatalogCensusWorker, LivenessState, LocalSessionCatalog, Recoverability,
    SESSION_CATALOG_QUERY_SCHEMA_VERSION, SessionCatalogQuery, SessionClass, SessionDescriptor,
    SessionEffectiveLifecycle, SessionInspection, SessionLifecycle, SessionLiveness,
    SessionLivenessInput, SessionProbeStatus, StandaloneResurrectionReplayPolicy,
    inspect_local_sessions, list_local_sessions_isolated, project_session_liveness,
    query_local_sessions_isolated, recoverability_name,
};
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Args, Debug)]
pub(crate) struct ListArgs {
    /// Include only managed or standalone sessions.
    #[arg(long, value_enum)]
    pub(crate) class: Option<SessionClassFilter>,
    /// Skip the exact liveness probe. The list then reports `unprobed`, which
    /// is never presented as health.
    #[arg(long)]
    pub(crate) no_probe: bool,
    /// Total wall-clock budget shared by discovery census and probing. A census
    /// that cannot finish inside it returns a typed timeout instead of a partial
    /// list; sessions not reached by the remaining probe time stay `unprobed`.
    #[arg(long, default_value_t = 1_500, value_parser = clap::value_parser!(u64).range(0..=60_000))]
    pub(crate) probe_budget_ms: u64,
    /// Versioned provider-neutral bounded catalog selection. Exact prioritized
    /// workspace/session identities are retained before deterministic fill.
    #[arg(long, value_name = "JSON", conflicts_with = "class")]
    pub(crate) catalog_query_json: Option<String>,
}

fn parse_session_catalog_query(source: &str) -> Result<SessionCatalogQuery, CliError> {
    serde_json::from_str(source).map_err(|_| {
        CliError(format!(
            "invalid session catalog query; expected schemaVersion {SESSION_CATALOG_QUERY_SCHEMA_VERSION}"
        ))
    })
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum SessionClassFilter {
    Managed,
    Standalone,
}

pub(crate) fn execute(
    args: ListArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let budget = Duration::from_millis(args.probe_budget_ms);
    let census_started = Instant::now();
    let worker = CatalogCensusWorker::new(crate::current_hmux_executable()?);
    let catalog_query = args
        .catalog_query_json
        .as_deref()
        .map(parse_session_catalog_query)
        .transpose()?;
    if catalog_query.is_some() && !json {
        return Err(Box::new(CliError(
            "--catalog-query-json requires --json".into(),
        )));
    }
    let (descriptors, catalog_output) = match catalog_query {
        Some(query) => {
            let max_output_bytes = query.max_output_bytes();
            match query_local_sessions_isolated(catalog, &worker, query, budget) {
                Ok(snapshot) => {
                    let output = BoundedCatalogOutputMetadata {
                        complete: snapshot.complete,
                        prioritized_items: snapshot.prioritized_items,
                        omitted_count: snapshot.truncation.omitted_count,
                        max_output_bytes,
                    };
                    (snapshot.sessions, Some(output))
                }
                Err(error) => {
                    print_incomplete_census(&error)?;
                    return Err(Box::new(error));
                }
            }
        }
        None => match list_local_sessions_isolated(catalog, &worker, budget) {
            Ok(descriptors) => (filter_sessions(descriptors, args.class), None),
            Err(error) => {
                if json {
                    print_incomplete_census(&error)?;
                }
                return Err(Box::new(error));
            }
        },
    };
    let remaining_budget = budget.saturating_sub(census_started.elapsed());
    let sessions = if args.no_probe {
        descriptors
            .into_iter()
            .map(SessionInspection::unprobed)
            .collect()
    } else {
        inspect_local_sessions(
            catalog,
            descriptors,
            SESSION_INSPECTION_WORKERS,
            remaining_budget,
        )
    };
    let discovery_root = catalog.discovery_root().to_path_buf();
    let liveness: Vec<SessionLiveness> = sessions
        .iter()
        .map(|session| {
            session_liveness_for(&session.descriptor, session.probe_status(), &discovery_root)
        })
        .collect();
    if json {
        if let Some(metadata) = catalog_output {
            cli_println!(
                "{}",
                serialize_bounded_session_catalog(&sessions, &liveness, metadata)?
            )?;
        } else {
            cli_println!(
                "{}",
                serde_json::to_string_pretty(&sessions_with_liveness(&sessions, &liveness))?
            )?;
        }
    } else {
        cli_print!("{}", render_sessions(&sessions, &liveness))?;
    }
    Ok(())
}

pub(crate) fn print_incomplete_census(
    error: &CatalogCensusError,
) -> Result<(), Box<dyn std::error::Error>> {
    cli_println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "schemaVersion": 1,
            "complete": false,
            "sessions": [],
            "error": {
                "code": error.code(),
            },
        }))?
    )?;
    Ok(())
}

fn filter_sessions(
    sessions: Vec<SessionDescriptor>,
    filter: Option<SessionClassFilter>,
) -> Vec<SessionDescriptor> {
    sessions
        .into_iter()
        .filter(|session| match filter {
            None => true,
            Some(SessionClassFilter::Managed) => session.session_class == SessionClass::Managed,
            Some(SessionClassFilter::Standalone) => {
                session.session_class == SessionClass::Standalone
            }
        })
        .collect()
}

/// A recipe is keyed by session name, so an unnamed session can never have one.
fn session_liveness_for(
    session: &SessionDescriptor,
    probe: Option<SessionProbeStatus>,
    discovery_root: &Path,
) -> SessionLiveness {
    let automatic_recovery_supported =
        session.session_class == SessionClass::Standalone && session.provider_id == "local-shell";
    let recipe = automatic_recovery_supported
        .then(|| {
            session.session_name.as_deref().and_then(|name| {
                resurrection::resolve_if_saved(discovery_root, name)
                    .ok()
                    .flatten()
            })
        })
        .flatten();
    project_session_liveness(SessionLivenessInput {
        lifecycle: session.lifecycle,
        automatic_recovery_supported,
        verified_recipe: recipe.is_some(),
        replays_explicit_command: recipe.is_some_and(|recipe| {
            recipe.resurrection_replay_policy()
                == StandaloneResurrectionReplayPolicy::ConfirmExplicitCommand
        }),
        probe,
    })
}

#[derive(serde::Serialize)]
struct SessionWithLiveness<'a> {
    #[serde(flatten)]
    session: &'a SessionInspection,
    /// Whether attaching resumes, restarts, or fails. 현재 상태 자체는
    /// effectiveLifecycle/health가 이미 낸다 — 같은 사실을 두 이름으로 내면
    /// 언젠가 서로 어긋난다.
    recoverability: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    recoverability_reason: Option<&'static str>,
}

fn sessions_with_liveness<'a>(
    sessions: &'a [SessionInspection],
    liveness: &[SessionLiveness],
) -> Vec<SessionWithLiveness<'a>> {
    sessions
        .iter()
        .enumerate()
        .map(|(index, session)| {
            let projected = liveness.get(index).copied().unwrap_or(SessionLiveness {
                state: LivenessState::Unprobed,
                recoverability: Recoverability::Unknown,
            });
            SessionWithLiveness {
                session,
                recoverability: recoverability_name(projected.recoverability),
                recoverability_reason: match projected.recoverability {
                    Recoverability::Unrecoverable { reason } => Some(reason),
                    _ => None,
                },
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
struct BoundedCatalogOutputMetadata {
    complete: bool,
    prioritized_items: usize,
    omitted_count: usize,
    max_output_bytes: usize,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BoundedCatalogTruncation {
    items: bool,
    omitted_count: usize,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BoundedSessionCatalog<'a> {
    schema_version: u16,
    complete: bool,
    prioritized_items: usize,
    sessions: Vec<SessionWithLiveness<'a>>,
    truncation: BoundedCatalogTruncation,
}

fn serialize_bounded_session_catalog(
    sessions: &[SessionInspection],
    liveness: &[SessionLiveness],
    metadata: BoundedCatalogOutputMetadata,
) -> Result<String, CliError> {
    let original_items = sessions.len();
    let total_items = original_items.saturating_add(metadata.omitted_count);
    let mut included_items = original_items;
    loop {
        let omitted_count = total_items.saturating_sub(included_items);
        let document = BoundedSessionCatalog {
            schema_version: SESSION_CATALOG_QUERY_SCHEMA_VERSION,
            complete: metadata.complete,
            prioritized_items: metadata.prioritized_items,
            sessions: sessions_with_liveness(
                &sessions[..included_items],
                &liveness[..included_items.min(liveness.len())],
            ),
            truncation: BoundedCatalogTruncation {
                items: omitted_count > 0,
                omitted_count,
            },
        };
        let serialized = serde_json::to_string(&document).map_err(|_| {
            CliError("hmux_session_catalog_query_failed: serialization failed".into())
        })?;
        if serialized.len().saturating_add(1) <= metadata.max_output_bytes {
            return Ok(serialized);
        }
        if included_items <= metadata.prioritized_items {
            let message = if metadata.prioritized_items > 0 {
                "hmux_session_catalog_priority_output_limit: prioritized descriptors exceed the byte budget"
            } else {
                "hmux_session_catalog_output_limit: catalog envelope exceeds the byte budget"
            };
            return Err(CliError(message.into()));
        }
        included_items -= 1;
    }
}

fn render_sessions(sessions: &[SessionInspection], liveness: &[SessionLiveness]) -> String {
    if sessions.is_empty() {
        return "No Hmux sessions.\n".into();
    }
    let mut output = String::from("NAME\tID\tCLASS\tSTATE\tLIVE\tRECOVERY\tPID\n");
    for (index, session) in sessions.iter().enumerate() {
        let projected = liveness.get(index).copied().unwrap_or(SessionLiveness {
            state: LivenessState::Unprobed,
            recoverability: Recoverability::Unknown,
        });
        output.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            session.session_name.as_deref().unwrap_or("-"),
            short_session_id(&session.session_id),
            class_name(session.session_class),
            lifecycle_name(session.lifecycle),
            effective_lifecycle_name(session.effective_lifecycle),
            match projected.recoverability {
                Recoverability::Unrecoverable { reason } => reason,
                other => recoverability_name(other),
            },
            session.host_process.process_id,
        ));
    }
    output
}

pub(crate) fn short_session_id(session_id: &str) -> String {
    session_id
        .strip_prefix("standalone_")
        .unwrap_or(session_id)
        .chars()
        .take(8)
        .collect()
}

pub(crate) fn class_name(class: SessionClass) -> &'static str {
    match class {
        SessionClass::Managed => "managed",
        SessionClass::Standalone => "standalone",
    }
}

pub(crate) fn lifecycle_name(lifecycle: SessionLifecycle) -> &'static str {
    match lifecycle {
        SessionLifecycle::Ready => "ready",
        SessionLifecycle::Exited => "exited",
    }
}

pub(crate) fn effective_lifecycle_name(lifecycle: SessionEffectiveLifecycle) -> &'static str {
    match lifecycle {
        SessionEffectiveLifecycle::Ready => "ready",
        SessionEffectiveLifecycle::Stale => "stale",
        SessionEffectiveLifecycle::Incompatible => "incompatible",
        SessionEffectiveLifecycle::Exited => "exited",
        SessionEffectiveLifecycle::Unprobed => "unprobed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::descriptor;

    /// 미탐침 세션의 실제 투영값. 두 열은 같은 probe에서 파생되므로 픽스처도
    /// 일관해야 한다 — 아니면 실제로는 못 나오는 조합을 검증하게 된다.
    fn unprobed_liveness() -> SessionLiveness {
        SessionLiveness {
            state: LivenessState::Unprobed,
            recoverability: Recoverability::Unknown,
        }
    }

    /// 목록은 manifest 상태(STATE)와 지금 사실(LIVE)을 나란히 보여준다.
    #[test]
    fn list_prints_a_reusable_short_id() {
        let output = render_sessions(
            &[SessionInspection::unprobed(descriptor())],
            &[unprobed_liveness()],
        );
        assert_eq!(
            output,
            concat!(
                "NAME\tID\tCLASS\tSTATE\tLIVE\tRECOVERY\tPID\n",
                "dev\t99684cad\tstandalone\tready\tunprobed\tunknown\t100\n",
            )
        );
    }
}
