//! `hmux new` and `hmux restore`: start a detached standalone session, fresh
//! or from its saved recipe, and optionally attach to it.

use crate::session_list::short_session_id;
use crate::standalone_attach::attach_foreground;
use crate::terminal_attach_ui::refuse_nested_attach;
use crate::{CliError, resolve_runtime_executable, resurrection};
use clap::Args;
use hmux_client::{LocalSessionCatalog, StandaloneSessionCreator, TerminalEnvironment};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub(crate) struct NewArgs {
    /// Human-readable name used by attach, read, and send-keys.
    #[arg(long)]
    pub(crate) name: Option<String>,

    /// Attach immediately after the session is ready.
    #[arg(long)]
    pub(crate) foreground: bool,

    /// Runtime executable; defaults to HMUX_RUNTIME or a bundled/sibling binary.
    #[arg(long, value_name = "PATH")]
    pub(crate) runtime: Option<PathBuf>,

    /// Set an explicit terminal capability variable for this session.
    #[arg(long = "env", value_name = "NAME=VALUE")]
    pub(crate) environment: Vec<String>,

    /// Explicitly remove a terminal capability variable for this session.
    #[arg(long = "unset-env", value_name = "NAME")]
    pub(crate) unset_environment: Vec<String>,

    /// Command to run; defaults to $SHELL, then /bin/sh.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub(crate) command: Vec<String>,
}

/// `--env` by name only: its values never reach a log, a panic or a failed
/// test.
impl std::fmt::Debug for NewArgs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<_> = self
            .environment
            .iter()
            .map(|assignment| assignment.split_once('=').map_or("?", |(name, _)| name))
            .collect();
        formatter
            .debug_struct("NewArgs")
            .field("name", &self.name)
            .field("foreground", &self.foreground)
            .field("runtime", &self.runtime)
            .field("environment", &names)
            .field("unset_environment", &self.unset_environment)
            .field("command", &self.command)
            .finish()
    }
}

#[derive(Args, Debug)]
pub(crate) struct RestoreArgs {
    /// Saved standalone session name.
    pub(crate) session: String,

    /// Confirm re-running a recipe that used an explicit command.
    #[arg(long)]
    pub(crate) run: bool,

    /// Attach immediately after the replacement session is ready.
    #[arg(long)]
    pub(crate) foreground: bool,

    /// Runtime executable; defaults to HMUX_RUNTIME or a bundled/sibling binary.
    #[arg(long, value_name = "PATH")]
    pub(crate) runtime: Option<PathBuf>,
}

pub(crate) fn new(
    args: NewArgs,
    discovery_root: Option<&Path>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    refuse_nested_attach(args.foreground)?;
    let cwd = std::env::current_dir()?.canonicalize()?;
    let (columns, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let request = hmux_client::StandaloneCreateRequest::new(
        cwd,
        args.name,
        args.command,
        rows.max(1),
        columns.max(1),
    )?
    .with_terminal_environment(parse_terminal_environment(
        &args.environment,
        &args.unset_environment,
    )?)?;
    let runtime = resolve_runtime_executable(args.runtime)?;
    let mut creator = StandaloneSessionCreator::new(runtime);
    if let Some(root) = discovery_root {
        creator = creator.with_discovery_root(absolute_discovery_root(root)?);
    }
    let created = creator.create(request)?;
    let session = created.session().clone();
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "sessionName": created.receipt().session_name(),
                "sessionId": created.receipt().session_id(),
                "workspaceId": created.receipt().workspace_id(),
                "attach": format!("hmux attach {}", created.receipt().session_name()),
            }))?
        )?;
    } else {
        cli_println!(
            "Started hmux shell \"{}\" ({})",
            created.receipt().session_name(),
            short_session_id(created.receipt().session_id())
        )?;
        cli_println!(
            "Reattach with: hmux attach {}",
            created.receipt().session_name()
        )?;
    }
    if args.foreground {
        attach_foreground(&session, false)?;
    }
    Ok(())
}

pub(crate) fn restore(
    args: RestoreArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    refuse_nested_attach(args.foreground)?;
    let resolved = resurrection::resolve_and_migrate(catalog.discovery_root(), &args.session)?;
    let recipe = resolved.recipe();
    if recipe.requires_operator_confirmation() && !args.run {
        return Err(Box::new(CliError(format!(
            "`{}` used an explicit command; pass --run to confirm replay",
            recipe.session_name()
        ))));
    }
    let runtime = resolve_runtime_executable(args.runtime)?;
    let request = recipe.to_create_request()?;
    let creator =
        StandaloneSessionCreator::new(runtime).with_discovery_root(catalog.discovery_root());
    let created = creator.create(request)?;
    let session = created.session().clone();
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "restored": true,
                "migratedLegacyRecipe": resolved.migrated_legacy(),
                "sessionName": created.receipt().session_name(),
                "sessionId": created.receipt().session_id(),
            }))?
        )?;
    } else {
        if resolved.migrated_legacy() {
            cli_println!(
                "Imported legacy resurrection recipe for \"{}\"",
                created.receipt().session_name()
            )?;
        }
        cli_println!(
            "Restored hmux shell \"{}\" ({})",
            created.receipt().session_name(),
            short_session_id(created.receipt().session_id())
        )?;
    }
    if args.foreground {
        attach_foreground(&session, false)?;
    }
    Ok(())
}

fn parse_terminal_environment(
    assignments: &[String],
    removals: &[String],
) -> Result<TerminalEnvironment, CliError> {
    let mut values = BTreeMap::new();
    for assignment in assignments {
        let Some((key, value)) = assignment.split_once('=') else {
            return Err(CliError(format!(
                "--env requires NAME=VALUE, got `{assignment}`"
            )));
        };
        if values
            .insert(key.to_string(), Some(value.to_string()))
            .is_some()
        {
            return Err(CliError(format!(
                "terminal environment override `{key}` was specified more than once"
            )));
        }
    }
    for key in removals {
        if values.insert(key.to_string(), None).is_some() {
            return Err(CliError(format!(
                "terminal environment override `{key}` was specified more than once"
            )));
        }
    }
    TerminalEnvironment::new(values).map_err(|error| CliError(error.to_string()))
}

fn absolute_discovery_root(path: &Path) -> Result<PathBuf, io::Error> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Ok(std::env::current_dir()?.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn a_new_command_shows_its_env_by_name_alone() {
        let cli = Cli::try_parse_from([
            "hmux",
            "new",
            "--env",
            "COLORTERM=fixture-secret-colorterm",
            "--unset-env",
            "NO_COLOR",
        ])
        .unwrap();
        let Command::New(args) = &cli.command else {
            panic!("expected new")
        };
        let environment =
            parse_terminal_environment(&args.environment, &args.unset_environment).unwrap();
        for shown in [
            format!("{cli:?}"),
            format!("{cli:#?}"),
            format!("{environment:?}"),
        ] {
            assert!(
                shown.contains("COLORTERM") && shown.contains("NO_COLOR"),
                "{shown}"
            );
            assert!(!shown.contains("fixture-secret-colorterm"), "{shown}");
        }
    }

    #[test]
    fn parses_explicit_terminal_environment_without_forcing_color() {
        let cli = Cli::try_parse_from([
            "hmux",
            "new",
            "--env",
            "NO_COLOR=1",
            "--unset-env",
            "COLORTERM",
        ])
        .unwrap();
        let Command::New(args) = cli.command else {
            panic!("expected new")
        };

        let environment =
            parse_terminal_environment(&args.environment, &args.unset_environment).unwrap();

        assert_eq!(
            environment.values().get("NO_COLOR"),
            Some(&Some("1".to_string()))
        );
        assert_eq!(environment.values().get("COLORTERM"), Some(&None));
        assert!(!environment.values().contains_key("FORCE_COLOR"));
    }
}
