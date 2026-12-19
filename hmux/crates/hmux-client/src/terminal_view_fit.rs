//! Attaches to a terminal that is larger than its Host can show.
//!
//! Hosts started before #2522 was fixed refuse every view of a terminal that
//! needs more memory than they spend on one. Nothing is wrong with the
//! terminal, and the Host still takes a new size from a client without a view.
//! So a refused writer makes the terminal smaller and attaches again, and tells
//! its caller how large the terminal may be from now on.

use crate::local_session::resize_before;
use crate::{ClientError, HostErrorCode, LocalConnection, TerminalSurfaceAttachment};
use std::time::{Duration, Instant};

/// Tried first. Those Hosts spend 16 MiB on a view, 88 bytes and the text on
/// each cell, and copy two screens once there is history: 80,000 cells leave
/// room for emoji and some links.
const FIRST_CELL_LIMIT: u32 = 80_000;
/// The size isn't why a smaller terminal is refused.
const LEAST_CELL_LIMIT: u32 = 20_000;
/// Width goes first, down to this: lines end long before it, and the height
/// holds what a person came to read.
const KEPT_COLUMNS: u32 = 200;
const RESIZE_TIMEOUT: Duration = Duration::from_secs(6);

/// A view, and how many cells the terminal may have to keep it. `None` while
/// the Host showed the terminal as it was.
pub struct FittedTerminalSurface {
    pub surface: TerminalSurfaceAttachment,
    pub cell_limit: Option<u32>,
}

impl ClientError {
    /// True when the Host refused a view only because this terminal is too
    /// large for it. Those Hosts answer with the code of any other used-up
    /// resource, so their message tells.
    #[must_use]
    pub fn is_terminal_too_large_to_show(&self) -> bool {
        let message = match self {
            Self::HostRefused {
                code: HostErrorCode::ResourceLimit,
                message,
                ..
            } => message,
            Self::RelayedFailure { code, message, .. } if code == "hmux_resource_limit" => message,
            _ => return false,
        };
        message.contains("complete viewport requires")
    }
}

/// Runs `attach`, and as long as the Host finds the terminal too large, makes
/// it smaller through a connection from `connect_writer` and attaches again.
///
/// When that can't help, the Host's own refusal is the answer.
pub fn attach_fitted_terminal_surface<E>(
    mut attach: impl FnMut() -> Result<TerminalSurfaceAttachment, E>,
    mut connect_writer: impl FnMut() -> Result<LocalConnection, E>,
    client_error: impl Fn(&E) -> Option<&ClientError>,
) -> Result<FittedTerminalSurface, E> {
    let mut cell_limit = None;
    loop {
        let refusal = match attach() {
            Ok(surface) => {
                return Ok(FittedTerminalSurface {
                    surface,
                    cell_limit,
                });
            }
            Err(refusal) => refusal,
        };
        if !client_error(&refusal).is_some_and(ClientError::is_terminal_too_large_to_show) {
            return Err(refusal);
        }
        let Ok(mut writer) = connect_writer() else {
            return Err(refusal);
        };
        match make_smaller(&mut writer) {
            Ok(Some(limit)) => cell_limit = Some(limit),
            Ok(None) | Err(_) => return Err(refusal),
        }
    }
}

/// Makes the terminal one step smaller and returns the cells it may have now,
/// or `None` when it is small already. Every step at least halves what is above
/// the first limit's reach, so the steps end.
fn make_smaller(writer: &mut LocalConnection) -> Result<Option<u32>, ClientError> {
    let screen = writer.require_initial_snapshot()?;
    let (columns, rows) = (u32::from(screen.columns), u32::from(screen.rows));
    let Some(limit) = next_cell_limit(columns * rows) else {
        return Ok(None);
    };
    let (columns, rows) = fitted_grid(columns, rows, limit);
    resize_before(writer, rows, columns, Instant::now() + RESIZE_TIMEOUT)?;
    Ok(Some(limit))
}

fn next_cell_limit(cells: u32) -> Option<u32> {
    let limit = if cells > FIRST_CELL_LIMIT {
        FIRST_CELL_LIMIT
    } else {
        cells / 2
    };
    (limit >= LEAST_CELL_LIMIT).then_some(limit)
}

/// `fitTerminalGrid` in the app gives the pane the same size.
fn fitted_grid(columns: u32, rows: u32, limit: u32) -> (u16, u16) {
    let columns = columns.min((limit / rows).max(KEPT_COLUMNS));
    let rows = rows.min(limit / columns);
    // Both only got smaller, and both were a terminal's size before.
    (columns as u16, rows as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RetryDirective;

    fn refused(code: HostErrorCode, message: &str) -> ClientError {
        ClientError::HostRefused {
            code,
            message: message.into(),
            retry: RetryDirective::Never,
        }
    }

    #[test]
    fn only_a_view_refused_for_its_size_counts() {
        for message in [
            "complete viewport requires more than 16777216 capture bytes",
            "complete viewport requires 4194400 encoded bytes, maximum is 4194304",
        ] {
            assert!(
                refused(HostErrorCode::ResourceLimit, message).is_terminal_too_large_to_show(),
                "{message}"
            );
            assert!(
                ClientError::RelayedFailure {
                    code: "hmux_resource_limit".into(),
                    message: message.into(),
                    retry: RetryDirective::Never,
                }
                .is_terminal_too_large_to_show(),
                "{message}"
            );
        }
        assert!(
            !refused(
                HostErrorCode::ResourceLimit,
                "Hmux subscriber output backlog requires snapshot recovery",
            )
            .is_terminal_too_large_to_show()
        );
        assert!(
            !refused(
                HostErrorCode::UnsupportedCapability,
                "complete viewport requires terminal_viewport_multipart_v1 capability",
            )
            .is_terminal_too_large_to_show()
        );
    }

    #[test]
    fn a_smaller_terminal_gives_up_width_before_height() {
        assert_eq!(fitted_grid(788, 137, 80_000), (583, 137));
        assert_eq!(fitted_grid(1024, 256, 80_000), (312, 256));
        assert_eq!(fitted_grid(512, 512, 80_000), (200, 400));
        assert_eq!(fitted_grid(120, 40, 80_000), (120, 40));
        // Narrower than the width that is kept: only rows are left to give up.
        assert_eq!(fitted_grid(100, 800, 40_000), (100, 400));
    }

    #[test]
    fn the_steps_end_where_the_size_is_not_the_reason() {
        let mut cells = 1024 * 1024;
        let mut limits = Vec::new();
        while let Some(limit) = next_cell_limit(cells) {
            limits.push(limit);
            cells = limit;
        }
        assert_eq!(limits, [80_000, 40_000, 20_000]);
        assert_eq!(next_cell_limit(80 * 24), None);
    }
}
