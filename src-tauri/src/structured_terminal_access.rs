use hmux_client::{
    ClientError, ConnectionRecord, TerminalSurfaceAccess, TerminalSurfaceAttachment,
};
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// How often the WebView redraws a pane in a Space that is not on screen.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);

/// The clock every hidden pane shares, so they wake the WebView together once
/// per interval instead of once each.
static HIDDEN_FRAME_CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Time left from `elapsed` on the shared clock to its next tick.
fn until_next_hidden_frame(elapsed: Duration) -> Duration {
    let into_tick = elapsed.as_nanos() % HIDDEN_FRAME_INTERVAL.as_nanos();
    HIDDEN_FRAME_INTERVAL - Duration::from_nanos(into_tick as u64)
}

/// Parses the UI's requested terminal authority once at the IPC boundary.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestedTerminalSurfaceAccess {
    /// Follows the agent's state without seeing its screen: a read-only
    /// attachment that delivers control records only.
    Semantic,
    ReadOnly,
    Writer,
}

impl RequestedTerminalSurfaceAccess {
    pub(crate) fn surface_access(self) -> TerminalSurfaceAccess {
        match self {
            Self::Semantic | Self::ReadOnly => TerminalSurfaceAccess::ReadOnly,
            Self::Writer => TerminalSurfaceAccess::Writer,
        }
    }

    pub(crate) fn delivery(self) -> StructuredTerminalDelivery {
        match self {
            Self::Semantic => StructuredTerminalDelivery::Control,
            Self::ReadOnly | Self::Writer => StructuredTerminalDelivery::Viewport,
        }
    }
}

/// Which of a structured attachment's records reach its WebView. Every
/// platform adapter reads through this, so the rule has one owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StructuredTerminalDelivery {
    /// Terminal and control records, for a pane that presents the viewport.
    Viewport,
    /// Control records only. Terminal records are still applied by the
    /// client, which keeps semantic state ordered, but never cross IPC.
    Control,
}

impl StructuredTerminalDelivery {
    /// The attach-time terminal records this delivery forwards.
    pub(crate) fn initial_terminal_records(
        self,
        surface: &TerminalSurfaceAttachment,
    ) -> &[Vec<u8>] {
        match self {
            Self::Viewport => surface.initial_delivery_records(),
            Self::Control => &[],
        }
    }

    /// Blocks for the next record this delivery forwards. While its pane is
    /// `hidden`, frames wait for the shared tick and only the newest is
    /// forwarded; every other record is forwarded as it arrives.
    pub(crate) fn read(
        self,
        surface: &mut TerminalSurfaceAttachment,
        hidden: bool,
    ) -> Result<ConnectionRecord, ClientError> {
        match self {
            Self::Viewport if hidden => {
                let wait = until_next_hidden_frame(HIDDEN_FRAME_CLOCK.elapsed());
                surface.read_delivery_record_held_until(Instant::now() + wait)
            }
            Self::Viewport => surface.read_delivery_record(),
            Self::Control => surface.read_control_record().map(ConnectionRecord::Control),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exact_surface_authority_at_the_ipc_boundary() {
        let parse = |value: &str| serde_json::from_str::<RequestedTerminalSurfaceAccess>(value);
        let cases = [
            (
                "\"semantic\"",
                TerminalSurfaceAccess::ReadOnly,
                StructuredTerminalDelivery::Control,
            ),
            (
                "\"read_only\"",
                TerminalSurfaceAccess::ReadOnly,
                StructuredTerminalDelivery::Viewport,
            ),
            (
                "\"writer\"",
                TerminalSurfaceAccess::Writer,
                StructuredTerminalDelivery::Viewport,
            ),
        ];
        for (wire, access, delivery) in cases {
            let requested = parse(wire).expect("a known access must parse");
            assert_eq!(requested.surface_access(), access, "{wire}");
            assert_eq!(requested.delivery(), delivery, "{wire}");
        }
        assert!(parse("\"observer\"").is_err());
    }

    #[test]
    fn hidden_panes_wait_for_the_same_tick() {
        let ms = Duration::from_millis;
        for elapsed in [ms(3_001), ms(3_400), ms(3_999)] {
            assert_eq!(elapsed + until_next_hidden_frame(elapsed), ms(4_000));
        }
        // A read that starts on a tick waits for the next one.
        assert_eq!(until_next_hidden_frame(ms(4_000)), HIDDEN_FRAME_INTERVAL);
    }
}
