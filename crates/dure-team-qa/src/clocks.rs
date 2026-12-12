//! The clocks a team connection runs on.

use dure_hub_protocol::hello::CLIENT_READ_TIMEOUT;
use dure_hub_protocol::team::{TEAM_PING_INTERVAL, TEAM_PING_TIMEOUT};
use std::time::Duration;

/// How long a host writes nothing on a watch before it writes `quiet`
/// (contract 9.3).
pub const QUIET_AFTER: Duration = Duration::from_secs(8);

/// How long a host keeps a connection that never says anything: the hub's
/// `CONNECTION_TIMEOUT` (`crates/dure-app/phone-hub/src/server.rs`). One that
/// says a little now and then has its `PRE_AUTH_BUDGET`, ten seconds more.
pub const PRE_AUTH: Duration = Duration::from_secs(20);

/// How long the relay lets one direction of a connection say nothing
/// (`dure_relay::PIPE_IDLE_TIMEOUT`, held equal by a test).
pub const RELAY_IDLE: Duration = Duration::from_secs(15 * 60);

/// The clocks of contract 9.3 and 9.4, and the relay's idle cut, together.
///
/// The real host runs on [`Self::CONTRACT`]. Behind the relay's own cut, a
/// watch then has to be idle for more than a quarter of an hour; a relay of a
/// test's own may cut sooner. The fakes run on [`Self::FAST`], which keeps the
/// order between the clocks that a scenario relies on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clocks {
    /// The longest wait for the next frame. A client that reads nothing for
    /// this long treats the stream as lost.
    pub frame: Duration,
    /// How long a host writes nothing on a watch before it writes `quiet`.
    pub quiet: Duration,
    /// How often a watching client writes `ping`.
    pub ping: Duration,
    /// How long a host keeps a watch whose client has written nothing.
    pub ping_timeout: Duration,
    /// How long the relay lets one direction say nothing before it cuts.
    pub relay_idle: Duration,
    /// How long a host keeps a connection that never says anything.
    pub pre_auth: Duration,
}

impl Clocks {
    pub const CONTRACT: Self = Self {
        frame: CLIENT_READ_TIMEOUT,
        quiet: QUIET_AFTER,
        ping: TEAM_PING_INTERVAL,
        ping_timeout: TEAM_PING_TIMEOUT,
        relay_idle: RELAY_IDLE,
        pre_auth: PRE_AUTH,
    };

    /// The clocks of the fakes: a watch outlives the relay's cut in seconds,
    /// and a frame still has time to cross a busy machine.
    pub const FAST: Self = Self {
        frame: Duration::from_secs(5),
        quiet: Duration::from_millis(250),
        ping: Duration::from_millis(400),
        ping_timeout: Duration::from_millis(2_000),
        relay_idle: Duration::from_secs(15),
        pre_auth: Duration::from_secs(12),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order the contract's clocks keep, which a scenario relies on: a
    /// quiet host still writes before a client gives up, a pinging client
    /// survives a late ping or two, and the host ends a silent watch before
    /// the relay would; a caller has at least a frame's wait to say hello,
    /// and a stranger who never says it is the host's to drop, not the
    /// relay's: a relay that cut it first would free the host's pre-auth
    /// pool for it.
    #[test]
    fn the_clocks_keep_the_contracts_order() {
        for clocks in [Clocks::CONTRACT, Clocks::FAST] {
            assert!(clocks.quiet < clocks.frame, "{clocks:?}");
            assert!(clocks.ping * 3 <= clocks.ping_timeout, "{clocks:?}");
            assert!(clocks.ping_timeout < clocks.relay_idle, "{clocks:?}");
            assert!(clocks.frame <= clocks.pre_auth, "{clocks:?}");
            assert!(clocks.pre_auth < clocks.relay_idle, "{clocks:?}");
        }
    }
}
