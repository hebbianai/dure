use hmux_client::{
    ClientError, ConnectionRecord, TerminalSurfaceAccess, TerminalSurfaceAttachment,
};
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// How often a pane nobody can see gets a new picture.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);

/// The clock all hidden panes share, so their frames reach the WebView
/// together once per interval instead of once per pane.
static HIDDEN_FRAME_CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Time left from `elapsed` on the shared clock to its next tick.
fn until_next_hidden_frame(elapsed: Duration) -> Duration {
    let into_tick = elapsed.as_nanos() % HIDDEN_FRAME_INTERVAL.as_nanos();
    HIDDEN_FRAME_INTERVAL - Duration::from_nanos(into_tick as u64)
}

fn next_hidden_frame_due() -> Instant {
    Instant::now() + until_next_hidden_frame(HIDDEN_FRAME_CLOCK.elapsed())
}

/// Parses the UI's requested terminal authority once at the IPC boundary.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestedTerminalSurfaceAccess {
    /// Follows the agent's state without seeing its screen: a read-only
    /// attachment that delivers control records only.
    Semantic,
    /// Keeps the picture of a pane nobody can see: a read-only attachment
    /// that delivers the newest frame once per interval.
    Hidden,
    ReadOnly,
    Writer,
}

impl RequestedTerminalSurfaceAccess {
    pub(crate) fn surface_access(self) -> TerminalSurfaceAccess {
        match self {
            Self::Semantic | Self::Hidden | Self::ReadOnly => TerminalSurfaceAccess::ReadOnly,
            Self::Writer => TerminalSurfaceAccess::Writer,
        }
    }

    pub(crate) fn delivery(self) -> StructuredTerminalDelivery {
        match self {
            Self::Semantic => StructuredTerminalDelivery::Control,
            Self::Hidden => StructuredTerminalDelivery::HeldViewport,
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
    /// The same records, but a frame waits for the shared hidden tick and
    /// newer frames replace it. No other record waits.
    HeldViewport,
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
            Self::Viewport | Self::HeldViewport => surface.initial_delivery_records(),
            Self::Control => &[],
        }
    }

    /// Blocks for the next record this delivery forwards.
    pub(crate) fn read(
        self,
        surface: &mut TerminalSurfaceAttachment,
    ) -> Result<ConnectionRecord, ClientError> {
        match self {
            Self::Viewport => surface.read_delivery_record(),
            Self::HeldViewport => surface.read_held_delivery_record(next_hidden_frame_due),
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
                "\"hidden\"",
                TerminalSurfaceAccess::ReadOnly,
                StructuredTerminalDelivery::HeldViewport,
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
        // A frame that arrives on a tick waits for the next one.
        assert_eq!(until_next_hidden_frame(ms(4_000)), HIDDEN_FRAME_INTERVAL);
    }
}
