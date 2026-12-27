use clap::Args;
use hmux_client::{
    CatalogCensusError, CatalogCensusWorker, CatalogResolutionError, ClientError,
    ConnectionOptions, LocalAttachRole, LocalSessionCatalog, SessionSelector,
    resolve_local_session_isolated,
};
use std::error::Error;
use std::time::{Duration, Instant};

use crate::session_resolution::resolve_standalone;
use crate::{CliError, output};
use base64::Engine as _;
use hmux_host::tab_stop_repaint::home_column_after_tab_stops;

#[derive(Args, Debug)]
pub(crate) struct ReadArgs {
    /// Session name, exact id, or unique printed id prefix.
    pub(crate) session: String,

    /// Exact workspace id when the same session id exists in several workspaces.
    #[arg(long)]
    pub(crate) workspace: Option<String>,

    /// Maximum number of visible terminal lines to print.
    #[arg(long, short = 'n', default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=512))]
    pub(crate) lines: u16,

    /// One wall-clock budget for discovery and the initial screen handshake.
    #[arg(long, default_value_t = 2500, value_parser = clap::value_parser!(u64).range(1..=10_000))]
    pub(crate) deadline_ms: u64,
}

#[derive(Args, Debug)]
pub(crate) struct ScreenArgs {
    /// Standalone session name, exact id, or unique printed id prefix.
    pub(crate) session: String,

    /// Emit snapshot metadata and base64 repaint bytes.
    #[arg(long, value_enum, default_value_t = ScreenFormat::Ansi)]
    pub(crate) format: ScreenFormat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub(crate) enum ScreenFormat {
    Ansi,
    Json,
}

pub(crate) fn screen(
    args: ScreenArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = resolve_standalone(catalog, &args.session)?;
    let snapshot = session.read_screen(None)?;
    if json || args.format == ScreenFormat::Json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "sessionName": session.descriptor().session_name,
                "sequenceThrough": snapshot.sequence_through.to_string(),
                "rows": snapshot.rows,
                "columns": snapshot.columns,
                "encoding": format!("{:?}", snapshot.encoding),
                "alternateScreen": snapshot.alternate_screen,
                "cursorVisible": snapshot.cursor_visible,
                "truncated": snapshot.truncated,
                "repaintBase64": base64::engine::general_purpose::STANDARD
                    .encode(&snapshot.repaint_bytes),
            }))?
        )?;
    } else {
        if snapshot.truncated {
            eprintln!(
                "hmux: warning: screen snapshot truncated at {} bytes",
                snapshot.repaint_bytes.len()
            );
        }
        output::write_bytes(&snapshot.repaint_bytes)?;
        output::flush()?;
    }
    Ok(())
}

pub(crate) fn read(
    args: ReadArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(args.deadline_ms);
    let timeout = |stage: &str, cause: &dyn std::fmt::Display| -> Box<dyn Error> {
        Box::new(CliError(format!(
            "hmux_read_deadline_exceeded: stage={stage} deadlineMs={} elapsedMs={}; {cause}",
            args.deadline_ms,
            started.elapsed().as_millis(),
        )))
    };
    let session = match args.workspace {
        Some(workspace_id) => catalog
            .open_current_managed(&SessionSelector::new(&args.session, Some(workspace_id)))
            .map_err(|error| {
                if Instant::now() >= deadline {
                    timeout("discovery", &error)
                } else {
                    Box::new(error)
                }
            })?,
        None => resolve_local_session_isolated(
            catalog,
            &CatalogCensusWorker::new(crate::current_hmux_executable()?),
            &args.session,
            deadline.saturating_duration_since(Instant::now()),
        )
        .map_err(|error| {
            if matches!(
                error,
                CatalogResolutionError::Census(CatalogCensusError::TimedOut)
            ) || Instant::now() >= deadline
            {
                timeout("discovery", &error)
            } else {
                Box::new(error)
            }
        })?,
    };
    if Instant::now() >= deadline {
        return Err(timeout(
            "discovery",
            &"session resolution completed after the deadline",
        ));
    }
    let connection = session
        .connect_with_options(
            ConnectionOptions::new(LocalAttachRole::Observer, None)
                .with_handshake_deadline(deadline),
        )
        .map_err(|error| {
            let timed_out = matches!(
                &error, ClientError::Io { source, .. }
                    if source.kind() == std::io::ErrorKind::TimedOut
            );
            if timed_out || Instant::now() >= deadline {
                let stage = match &error {
                    ClientError::Io {
                        operation: "hello_ack",
                        ..
                    } => "hello_ack",
                    ClientError::Io {
                        operation: "screen_snapshot",
                        ..
                    } => "snapshot",
                    _ => "handshake",
                };
                timeout(stage, &error)
            } else {
                Box::new(error)
            }
        })?;
    let snapshot = connection.require_initial_snapshot()?;
    let sequence_through = snapshot.sequence_through;
    let (rows, columns, alternate_screen) =
        (snapshot.rows, snapshot.columns, snapshot.alternate_screen);
    let lines = recent_visible_lines(&snapshot.repaint_bytes, rows, columns, args.lines);
    // A passive one-shot observer needs no additional unbounded Detach write.
    // Closing the transport releases the Host subscription without changing the session.
    drop(connection);
    if Instant::now() >= deadline {
        return Err(timeout(
            "projection",
            &"screen projection completed after the deadline",
        ));
    }
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "sessionName": session.descriptor().session_name,
                "sequenceThrough": sequence_through.to_string(),
                "rows": rows,
                "columns": columns,
                "alternateScreen": alternate_screen,
                "lines": lines,
            }))?
        )?;
    } else if lines.is_empty() {
        // Silent success would look like an unreadable session. Full-screen
        // programs can draw nothing at all in a very short pane.
        eprintln!(
            "hmux: note: {}",
            blank_screen_note(rows, columns, alternate_screen)
        );
    } else {
        cli_println!("{}", lines.join("\n"))?;
    }
    Ok(())
}

fn blank_screen_note(rows: u16, columns: u16, alternate_screen: bool) -> String {
    let screen = if alternate_screen {
        "alternate"
    } else {
        "main"
    };
    format!(
        "screen is blank ({rows} rows x {columns} columns, {screen} screen); \
         the program has drawn no text at this size"
    )
}

fn recent_visible_lines(
    repaint_bytes: &[u8],
    rows: u16,
    columns: u16,
    maximum: u16,
) -> Vec<String> {
    // Hosts started before the producer fix still send repaints whose
    // tab-stop restoration displaces the first row; read them faithfully too.
    let mut repaint = repaint_bytes.to_vec();
    home_column_after_tab_stops(&mut repaint);
    let mut parser = vt100::Parser::new(
        std::num::NonZeroU16::new(rows).unwrap_or(std::num::NonZeroU16::MIN),
        std::num::NonZeroU16::new(columns).unwrap_or(std::num::NonZeroU16::MIN),
        0,
    );
    parser.process(&repaint);
    let contents = parser.screen().contents();
    let mut lines = contents
        .lines()
        .map(|line| line.trim_end().to_string())
        .collect::<Vec<_>>();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let retain = usize::from(maximum);
    if lines.len() > retain {
        lines.drain(..lines.len() - retain);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_bounded_read_with_exact_workspace_identity() {
        let cli = Cli::try_parse_from([
            "hmux",
            "read",
            "managed-session-1",
            "--workspace",
            "workspace-1",
            "--lines",
            "7",
        ])
        .unwrap();
        let Command::Read(args) = cli.command else {
            panic!("expected read")
        };
        assert_eq!(args.session, "managed-session-1");
        assert_eq!(args.workspace.as_deref(), Some("workspace-1"));
        assert_eq!(args.lines, 7);
        assert_eq!(args.deadline_ms, 2500);
    }

    #[test]
    fn recent_lines_are_plain_bounded_terminal_rows() {
        let lines = recent_visible_lines(b"\x1b[H\x1b[Jone\r\ntwo\r\nthree", 4, 20, 2);
        assert_eq!(lines, vec!["two", "three"]);
    }

    #[test]
    fn recent_lines_keep_the_first_row_after_restored_tab_stops() {
        // Shape of a Ghostty-core repaint from a Host without the producer
        // fix: restoring the default tab stops leaves the cursor at column 33,
        // then the first row of a full alternate screen is painted from there.
        let repaint = "\x1b[?1049h\x1b[3g\x1b[9G\x1bH\x1b[17G\x1bH\x1b[25G\x1bH\x1b[33G\x1bH\
            \x1b[0m• Working (1m 05s • esc to interrupt)\r\n\r\n\
            › Ask Codex to do anything\r\n  ? for shortcuts\x1b[3;3H";
        assert_eq!(
            recent_visible_lines(repaint.as_bytes(), 4, 40, 12),
            vec![
                "• Working (1m 05s • esc to interrupt)",
                "",
                "› Ask Codex to do anything",
                "  ? for shortcuts",
            ]
        );
    }
}
