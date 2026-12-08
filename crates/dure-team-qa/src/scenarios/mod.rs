//! The integration scenarios of lane Q1, each against a [`HostUnderTest`].
//!
//! A scenario returns a [`crate::Report`] with one check per rule, named by a
//! constant of its module, so a test or a native run can say which rule a
//! host broke. Scenarios about what an app shows (a hostile host, an altered
//! link, a host newer than the app) need the app under test, and come with
//! it.

pub mod flood;
pub mod hostile_member;
pub mod idle_watch;
pub mod kinds;
pub mod versions;

use crate::device::{Connected, Device, Ending, Transcript};
use crate::frames::{self, Frame};
use crate::under_test::{HostUnderTest, Member};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::team::MAX_TEAM_SMALL_BYTES;
use std::time::{Duration, Instant};

fn query_kind(host: &dyn HostUnderTest) -> HubRequest {
    HubRequest::TeamQueryV1 {
        organization_id: host.organization_id().to_string(),
    }
}

/// `member` asks the host's `hello` on its team id.
fn ask_hello(host: &dyn HostUnderTest, member: &Member) -> Transcript {
    Device::new(host.team_address()).call(
        member.credential.as_ref(),
        host.organization_id(),
        &query_kind(host),
        &[frames::hello_query()],
        host.clocks().frame,
    )
}

/// Whether `transcript` is a query that the host opened and answered.
fn answered(transcript: &Transcript) -> Result<(), String> {
    let names: Vec<_> = transcript.frames.iter().map(Frame::name).collect();
    if transcript.acked.is_some() && names == [Some("open"), Some("answer")] {
        Ok(())
    } else {
        Err(transcript.summary())
    }
}

/// Run `attempt` until it holds or `within` has passed, waiting a little
/// longer after each failure. The last failure says what was seen.
fn retrying(
    within: Duration,
    mut attempt: impl FnMut() -> Result<(), String>,
) -> Result<(), String> {
    let deadline = Instant::now() + within;
    let mut pause = Duration::from_millis(50);
    loop {
        let seen = attempt();
        if seen.is_ok() || Instant::now() + pause >= deadline {
            return seen;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_secs(1));
    }
}

/// How soon a held watch notices that it may be let go.
const LET_GO_WITHIN: Duration = Duration::from_millis(250);

/// How a watch went while it was held.
#[derive(Debug)]
pub struct Held {
    /// How long it was held.
    pub lasted: Duration,
    /// How it ended, when it ended before it was let go.
    pub ended: Option<String>,
    /// The longest time without a frame, until it was let go or ended.
    pub longest_gap: Duration,
    /// When the last frame came, from the start.
    pub last_frame: Duration,
}

/// A member's open watch.
pub struct Watcher {
    session: Connected,
    wait: Duration,
}

impl Watcher {
    /// Open a watch as `member` and read through its first `watched` frame.
    ///
    /// # Errors
    /// What came instead.
    pub fn open(host: &dyn HostUnderTest, member: &Member) -> Result<Self, String> {
        let wait = host.clocks().frame;
        let organization_id = host.organization_id().to_string();
        let mut session = Device::new(host.team_address())
            .connect(wait)
            .map_err(|ending| format!("dial: {ending:?}"))?;
        let token = member.credential.token(&session.facts(&organization_id));
        session
            .greet(&token, HubRequest::TeamWatchV1 { organization_id }, wait)
            .map_err(|ending| format!("hello: {ending:?}"))?;
        let mut watcher = Self { session, wait };
        watcher.expect("open")?;
        watcher
            .session
            .line()
            .write(&frames::watch().bytes, MAX_TEAM_SMALL_BYTES)
            .map_err(|end| format!("watch: {end:?}"))?;
        watcher.expect("watched")?;
        Ok(watcher)
    }

    fn expect(&mut self, name: &str) -> Result<Frame, String> {
        match self.session.read(self.wait) {
            Ok(frame) if frame.name() == Some(name) => Ok(frame),
            Ok(frame) => Err(format!("{name} expected, {:?} came", frame.value)),
            Err(ending) => Err(format!("{name} expected, the watch ended: {ending:?}")),
        }
    }

    /// Keep the watch as an app does, writing `ping` every `every` and
    /// reading what comes, for as long as `go_on` says: it is asked at least
    /// every [`LET_GO_WITHIN`]. A `refused` frame ends the watch, as the
    /// host's last word.
    pub fn hold(&mut self, every: Duration, mut go_on: impl FnMut() -> bool) -> Held {
        let started = Instant::now();
        let mut last_frame = started;
        let mut longest_gap = Duration::ZERO;
        let ended = 'held: loop {
            if !go_on() {
                break None;
            }
            let ping = self
                .session
                .line()
                .write(&frames::ping().bytes, MAX_TEAM_SMALL_BYTES);
            if let Err(end) = ping {
                break Some(format!("{:?}", Ending::After(end)));
            }
            let next_ping = Instant::now() + every;
            while let Some(left) = next_ping.checked_duration_since(Instant::now()) {
                if !go_on() {
                    break 'held None;
                }
                match self.session.poll(left.min(LET_GO_WITHIN)) {
                    Ok(Some(frame)) => {
                        longest_gap = longest_gap.max(last_frame.elapsed());
                        last_frame = Instant::now();
                        if let Some(code) = frame.refusal() {
                            break 'held Some(format!("refused {code}"));
                        }
                    }
                    Ok(None) => {}
                    Err(ending) => break 'held Some(format!("{ending:?}")),
                }
            }
        };
        Held {
            lasted: started.elapsed(),
            ended,
            longest_gap: longest_gap.max(last_frame.elapsed()),
            last_frame: last_frame.duration_since(started),
        }
    }

    /// Read until the watch ends, at most `within`: every frame, and how it
    /// ended (`None` if it had not ended by then).
    pub fn until_end(&mut self, within: Duration) -> (Vec<Frame>, Option<Ending>) {
        let deadline = Instant::now() + within;
        let mut frames = Vec::new();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match self.session.poll(left) {
                Ok(Some(frame)) => frames.push(frame),
                Ok(None) => break,
                Err(ending) => return (frames, Some(ending)),
            }
        }
        (frames, None)
    }
}
