//! Timing of a provider that can definitively decline a start. The conversation
//! queue owns the input and its wake. Nothing here authorizes a send.
use std::sync::Mutex;
use std::time::Duration;

use dure_app::AgentTimelineActiveTurnV1;
use tokio::time::Instant;

#[derive(Default)]
pub struct Admission {
    pub(super) serial: tokio::sync::Mutex<()>,
    timing: Mutex<Timing>,
}

#[derive(Default)]
struct Timing {
    active: Option<(AgentTimelineActiveTurnV1, Instant)>,
    retry: Option<(Instant, Duration)>,
    last_try: LastTry,
}

/// The one try an input gets after its time is over, before it is withdrawn.
#[derive(Clone, Copy, Default, PartialEq)]
enum LastTry {
    #[default]
    NotAsked,
    Due,
    Refused,
}

impl Admission {
    pub(crate) fn awaiting_answer(&self) -> bool {
        self.serial.try_lock().is_err()
    }

    pub(crate) fn output(&self, turn: &AgentTimelineActiveTurnV1) {
        let mut timing = self.timing.lock().unwrap();
        if let Some((running, at)) = &mut timing.active
            && running == turn
        {
            *at = Instant::now();
        }
    }

    pub(crate) fn started(&self, turn: AgentTimelineActiveTurnV1) {
        self.timing.lock().unwrap().active = Some((turn, Instant::now()));
    }

    pub(crate) fn ended(&self, turn: &AgentTimelineActiveTurnV1) {
        let mut timing = self.timing.lock().unwrap();
        if timing
            .active
            .as_ref()
            .is_some_and(|(active, _)| active == turn)
        {
            *timing = Timing::default();
        }
    }

    pub(super) fn answered(&self, back_off: bool) {
        let mut timing = self.timing.lock().unwrap();
        timing.last_try = match timing.last_try {
            LastTry::Due | LastTry::Refused if back_off => LastTry::Refused,
            _ => LastTry::NotAsked,
        };
        timing.retry = back_off.then(|| {
            let delay = timing.retry.map_or(Duration::from_secs(30), |(_, last)| {
                (last * 2).min(Duration::from_secs(300))
            });
            (Instant::now() + delay, delay)
        });
    }

    /// Whether the provider refused the last try. The first call makes that
    /// try due at once: the computer can have slept since the one before.
    pub(super) fn refused_last_try(&self) -> bool {
        let mut timing = self.timing.lock().unwrap();
        if timing.last_try == LastTry::NotAsked {
            timing.last_try = LastTry::Due;
            timing.retry = None;
        }
        timing.last_try == LastTry::Refused
    }

    pub(super) fn delay(&self) -> Option<Duration> {
        let timing = self.timing.lock().unwrap();
        let quiet = timing
            .active
            .as_ref()
            .map(|(_, at)| *at + Duration::from_secs(15 * 60));
        let next = quiet.max(timing.retry.map(|(at, _)| at))?;
        next.checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    }

    pub(super) fn quiet(&self) -> Option<AgentTimelineActiveTurnV1> {
        self.timing
            .lock()
            .unwrap()
            .active
            .as_ref()
            .map(|(turn, _)| turn.clone())
    }
}
