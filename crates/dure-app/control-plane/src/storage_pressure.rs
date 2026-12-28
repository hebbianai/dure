//! When a volume holding registered projects runs short of space, and how one
//! warning covers the whole episode.
//!
//! Only the volume's free space is read, as the disk reclaimer and build
//! storage admission read it; no folder is measured in the background. An
//! episode opens the first time either trigger holds:
//!
//! - **Low**: free space is below the low line, 20 GiB or a tenth of a disk
//!   smaller than 200 GiB ([`GitCheckoutVolume::is_low`]), the line the
//!   desktop's low-disk notice draws from the same reading.
//! - **Falling fast**: over at least the last half hour (at most the last
//!   hour), free space fell by 5 GiB an hour or more, and at that rate it
//!   reaches the low line within 3 hours.
//!
//! The episode keeps its lowest free space. It ends once free space has
//! risen at least one low line above that lowest point, is above the low
//! line, and has stayed so without falling fast for an hour; or once it is
//! 24 hours old. The next trigger after that opens a new episode.
//!
//! Two clocks, neither of which a wall-clock step moves: the fall rate uses
//! the monotonic clock, which pauses while the host sleeps, so a night's
//! sleep is no trend; the episode's age and its calm hour use a clock that
//! keeps counting through sleep, so a laptop's day is a day.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use dure_git_checkout::GitCheckoutVolume;
use serde::{Deserialize, Serialize};

const HOUR: Duration = Duration::from_secs(60 * 60);
const GIB: u64 = 1024 * 1024 * 1024;

/// How often each volume's free space is read. Disks fill over hours.
pub(crate) const SAMPLE_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// The fall rate looks back at most this far ...
const RATE_WINDOW: Duration = HOUR;
/// ... and only once its readings span this long, so one build's burst of
/// temporary files is not taken for a trend.
const MIN_RATE_SPAN: Duration = Duration::from_secs(30 * 60);
/// Falling fast means at least this much an hour ...
const FAST_FALL_BYTES_PER_HOUR: u64 = 5 * GIB;
/// ... with the low line this close at that rate.
const FALL_HORIZON: Duration = Duration::from_secs(3 * 60 * 60);
/// How long free space stays recovered before the episode ends.
const CALM_PERIOD: Duration = HOUR;
/// An episode ends after this long even if space never recovers, so a host
/// that stays low is reminded once a day.
const MAX_EPISODE: Duration = Duration::from_secs(24 * 60 * 60);

/// One volume's open episode, as it is kept across restarts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PressureEpisode {
    /// Wall-clock start: names the episode's Messages and dates it across a
    /// restart.
    pub opened_at_ms: i64,
    pub lowest_free_bytes: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub enum PressureChange {
    Unchanged,
    Opened,
    Closed,
}

/// When one reading was taken, on each clock.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    /// Pauses while the host sleeps: for the fall rate.
    pub at: Instant,
    /// Since boot, sleep included: for the episode's age and calm hour.
    pub since_boot: Duration,
    pub wall_ms: i64,
}

/// One volume's recent free space and its episode.
#[derive(Debug, Default)]
pub struct VolumePressure {
    /// `(read at, free bytes)`, oldest first, within the rate window.
    readings: VecDeque<(Instant, u64)>,
    episode: Option<OpenEpisode>,
}

#[derive(Debug)]
struct OpenEpisode {
    kept: PressureEpisode,
    /// On the clock that counts sleep.
    opened: Duration,
    /// Since when free space has been recovered and not falling.
    calm_since: Option<Duration>,
}

impl VolumePressure {
    /// An episode that was open before the control plane restarted stays
    /// open, its age carried over from the wall clock once.
    pub fn resumed(episode: PressureEpisode, now: Reading) -> Self {
        let age_ms = u64::try_from(now.wall_ms.saturating_sub(episode.opened_at_ms)).unwrap_or(0);
        Self {
            readings: VecDeque::new(),
            episode: Some(OpenEpisode {
                kept: episode,
                opened: now.since_boot.saturating_sub(Duration::from_millis(age_ms)),
                calm_since: None,
            }),
        }
    }

    pub fn episode(&self) -> Option<&PressureEpisode> {
        self.episode.as_ref().map(|episode| &episode.kept)
    }

    /// Records one reading of the volume.
    pub fn observe(&mut self, now: Reading, volume: &GitCheckoutVolume) -> PressureChange {
        self.readings.push_back((now.at, volume.free_bytes));
        while self
            .readings
            .front()
            .is_some_and(|(read_at, _)| now.at.duration_since(*read_at) > RATE_WINDOW)
        {
            self.readings.pop_front();
        }
        let falling_fast = self.fast_fall_per_hour(now.at, volume).is_some();
        let Some(episode) = self.episode.as_mut() else {
            if !volume.is_low() && !falling_fast {
                return PressureChange::Unchanged;
            }
            self.episode = Some(OpenEpisode {
                kept: PressureEpisode {
                    opened_at_ms: now.wall_ms,
                    lowest_free_bytes: volume.free_bytes,
                },
                opened: now.since_boot,
                calm_since: None,
            });
            return PressureChange::Opened;
        };
        let kept = &mut episode.kept;
        kept.lowest_free_bytes = kept.lowest_free_bytes.min(volume.free_bytes);
        let recovered = volume.free_bytes
            >= kept.lowest_free_bytes.saturating_add(volume.low_line())
            && !volume.is_low()
            && !falling_fast;
        episode.calm_since = if recovered {
            Some(episode.calm_since.unwrap_or(now.since_boot))
        } else {
            None
        };
        let calm_long_enough = episode
            .calm_since
            .is_some_and(|since| now.since_boot.saturating_sub(since) >= CALM_PERIOD);
        if calm_long_enough || now.since_boot.saturating_sub(episode.opened) >= MAX_EPISODE {
            self.episode = None;
            return PressureChange::Closed;
        }
        PressureChange::Unchanged
    }

    /// How many bytes an hour free space falls, when it falls fast enough to
    /// reach the low line within the horizon.
    pub fn fast_fall_per_hour(&self, at: Instant, volume: &GitCheckoutVolume) -> Option<u64> {
        let (oldest_at, oldest_free) = *self.readings.front()?;
        let span = at.duration_since(oldest_at);
        if span < MIN_RATE_SPAN {
            return None;
        }
        let fallen = oldest_free.checked_sub(volume.free_bytes)?;
        let per_hour = u128::from(fallen) * HOUR.as_millis() / span.as_millis();
        let above_low = u128::from(volume.free_bytes.saturating_sub(volume.low_line()));
        let reaches_low = above_low * HOUR.as_millis() <= per_hour * FALL_HORIZON.as_millis();
        (per_hour >= u128::from(FAST_FALL_BYTES_PER_HOUR) && reaches_low)
            .then(|| u64::try_from(per_hour).unwrap_or(u64::MAX))
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / GIB as f64)
}

/// One reclaimable `CACHEDIR.TAG` build output folder named in a disk-pressure
/// warning so the reader can free space immediately (#2685).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReclaimableBuildOutputHint {
    pub project_id: String,
    pub path: String,
    pub size_bytes: u64,
}

/// The warning a lead receives: a title and a Markdown body, both saying what
/// is true at this reading.
pub fn warning_message(
    volume: &GitCheckoutVolume,
    fall_per_hour: Option<u64>,
    project_names: &[String],
) -> (String, String) {
    warning_message_with_candidates(volume, fall_per_hour, project_names, &[])
}

pub fn warning_message_with_candidates(
    volume: &GitCheckoutVolume,
    fall_per_hour: Option<u64>,
    project_names: &[String],
    candidates: &[ReclaimableBuildOutputHint],
) -> (String, String) {
    let line = volume.low_line();
    let falling = fall_per_hour.filter(|per_hour| *per_hour > 0);
    let title = if volume.free_bytes < line {
        "Disk space is low on this host"
    } else if falling.is_some() {
        "Disk space is falling fast on this host"
    } else {
        "Disk space ran low on this host"
    };
    let mut body = format!(
        "Free space on the volume holding {} is **{} of {}**",
        project_names.join(", "),
        gib(volume.free_bytes),
        gib(volume.total_bytes),
    );
    if volume.free_bytes < line {
        body.push_str(&format!(", below the {} line.", gib(line)));
        if let Some(per_hour) = falling {
            body.push_str(&format!(
                " It is still falling about {} an hour.",
                gib(per_hour)
            ));
        }
    } else if let Some(per_hour) = falling {
        let hours = (volume.free_bytes - line) as f64 / per_hour as f64;
        body.push_str(&format!(
            ". It is falling about {} an hour, which reaches the {} line in about {:.1} hours.",
            gib(per_hour),
            gib(line),
            hours,
        ));
    } else {
        body.push('.');
    }
    body.push_str(" Builds in these projects' worktrees fail with \"No space left on device\" when it runs out.\n\n");
    if !candidates.is_empty() {
        body.push_str("Largest reclaimable build outputs in merged, unused worktrees. Each command removes all eligible worktrees and build outputs in that project. Omit `--yes` to preview.\n");
        for candidate in candidates.iter().take(3) {
            body.push_str(&format!(
                "- **{}** `{}` — reclaim with `dure storage reclaim --project {} --yes`\n",
                gib(candidate.size_bytes),
                candidate.path.replace(['\n', '\r', '`'], "?"),
                candidate.project_id,
            ));
        }
        body.push('\n');
    }
    body.push_str(&format!(
        "- `dure storage` shows which worktrees hold the build output; `--project ID` measures one project.\n\
         - `dure storage reclaim` lists eligible worktrees and build outputs. Add `--yes` to remove them. Branches and commits are kept.\n\n\
         This is the only warning until free space has recovered {} above its lowest point for an hour, or for 24 hours.",
        gib(line),
    ));
    (title.to_owned(), body)
}
