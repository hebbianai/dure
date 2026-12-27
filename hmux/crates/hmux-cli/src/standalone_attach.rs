//! `hmux attach`: resolve a standalone session, recover it when it is missing
//! or stale, and attach in the foreground.

use crate::session_list::print_incomplete_census;
use crate::session_resolution::require_standalone;
use crate::terminal_attach_ui::{self, refuse_nested_attach};
use crate::{
    CATALOG_CENSUS_BUDGET, CliError, attach_recovery, managed_attach, resolve_runtime_executable,
};
use clap::Args;
use hmux_client::{
    CatalogCensusWorker, LocalAttachRole, LocalConnection, LocalSession, LocalSessionCatalog,
    SessionProbeStatus, probe_local_session_exact, resolve_local_session_isolated,
    resolve_local_session_name_isolated,
};
use hmux_host::local_protocol::FrameBody;

#[derive(Args, Debug)]
pub(crate) struct AttachArgs {
    /// Standalone session name, exact id, or unique printed id prefix.
    #[arg(conflicts_with_all = ["target", "name"])]
    pub(crate) session: Option<String>,

    /// tmux-compatible target spelling.
    #[arg(short = 't', long = "target", conflicts_with_all = ["session", "name"])]
    pub(crate) target: Option<String>,

    /// Resolve one exact standalone session name.
    #[arg(long, conflicts_with_all = ["session", "target"])]
    pub(crate) name: Option<String>,

    /// Attach as a read-only observer.
    #[arg(short = 'r', long = "read-only", alias = "observer")]
    pub(crate) read_only: bool,
}

impl AttachArgs {
    pub(crate) fn identifier(&self) -> Result<&str, CliError> {
        self.session
            .as_deref()
            .or(self.target.as_deref())
            .ok_or_else(|| CliError("attach requires a session, --target, or --name".into()))
    }
}

pub(crate) fn execute(
    args: AttachArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    refuse_nested_attach(true)?;
    let identifier = args.identifier()?;
    let worker = CatalogCensusWorker::new(crate::current_hmux_executable()?);
    let resolved = match args.name.as_deref() {
        Some(name) => {
            resolve_local_session_name_isolated(catalog, &worker, name, CATALOG_CENSUS_BUDGET)
        }
        None => resolve_local_session_isolated(catalog, &worker, identifier, CATALOG_CENSUS_BUDGET),
    };
    let session = match resolved {
        Ok(session) => require_standalone(session)?,
        Err(error) if error.is_session_absent() => {
            let runtime = resolve_runtime_executable(None)?;
            match attach_recovery::recover_missing_named_attach(catalog, identifier, &runtime)? {
                Some(session) => session,
                None => return Err(Box::new(error)),
            }
        }
        Err(error) => {
            if json {
                if let Some(census_error) = error.census_error() {
                    print_incomplete_census(census_error)?;
                }
            }
            return Err(Box::new(error));
        }
    };
    let session = match probe_local_session_exact(catalog, session.descriptor()) {
        SessionProbeStatus::Healthy | SessionProbeStatus::IncompatibleProtocol => session,
        SessionProbeStatus::StaleTransport => {
            let runtime = resolve_runtime_executable(None)?;
            attach_recovery::recover_stale_attach(catalog, &session, &runtime)?
        }
        SessionProbeStatus::Exited => {
            return Err(Box::new(CliError(format!(
                "Hmux session `{identifier}` has exited; use `hmux restore`"
            ))));
        }
        SessionProbeStatus::GenerationChanged => {
            return Err(Box::new(CliError(format!(
                "Hmux session `{identifier}` changed generation; retry attach"
            ))));
        }
    };
    attach_foreground(&session, args.read_only)?;
    Ok(())
}

pub(crate) fn attach_foreground(
    session: &LocalSession,
    read_only: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if !read_only {
        return managed_attach::attach_standalone(session.clone());
    }
    let mut connection = session.connect(LocalAttachRole::Observer, None)?;
    let initial_repaint = connection.require_initial_snapshot()?.repaint_bytes.clone();
    let display_name = session
        .descriptor()
        .session_name
        .as_deref()
        .unwrap_or("shell")
        .to_string();
    terminal_attach_ui::write_terminal_repaint(&display_name, &initial_repaint, false)?;
    read_terminal_updates(&mut connection, &display_name)
}

fn read_terminal_updates(
    connection: &mut LocalConnection,
    display_name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    loop {
        match connection.read_body() {
            Ok(FrameBody::OutputDelta(delta)) => {
                terminal_attach_ui::write_terminal_delta(display_name, &delta.bytes)?;
            }
            Ok(FrameBody::ScreenSnapshot(snapshot)) => {
                terminal_attach_ui::write_terminal_repaint(
                    display_name,
                    &snapshot.repaint_bytes,
                    false,
                )?;
            }
            Ok(FrameBody::Exit(_)) => break,
            Ok(FrameBody::Error(error)) => {
                return Err(Box::new(CliError(error.message)));
            }
            Ok(_) => {}
            Err(error) if error.code() == "hmux_transport_closed" => break,
            Err(error) => return Err(Box::new(error)),
        }
    }
    connection.shutdown();
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_tmux_attach_alias_and_target_flag() {
        let cli = Cli::try_parse_from(["hmux", "a", "-t", "dev"]).unwrap();
        let Command::Attach(args) = cli.command else {
            panic!("expected attach")
        };
        assert_eq!(args.identifier().unwrap(), "dev");
    }

    #[test]
    fn parses_exact_name_attach_without_an_opaque_identity() {
        let cli = Cli::try_parse_from(["hmux", "attach", "--name", "dev"]).unwrap();
        let Command::Attach(args) = cli.command else {
            panic!("expected attach")
        };
        assert_eq!(args.name.as_deref(), Some("dev"));
        assert!(args.session.is_none());
        assert!(args.target.is_none());
    }
}
