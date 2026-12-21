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
pub(crate) struct PressureEpisode {
    /// Wall-clock start: names the episode's Messages and dates it across a
    /// restart.
    pub(crate) opened_at_ms: i64,
    pub(crate) lowest_free_bytes: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PressureChange {
    Unchanged,
    Opened,
    Closed,
}

/// When one reading was taken, on each clock.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reading {
    /// Pauses while the host sleeps: for the fall rate.
    pub(crate) at: Instant,
    /// Since boot, sleep included: for the episode's age and calm hour.
    pub(crate) since_boot: Duration,
    pub(crate) wall_ms: i64,
}

/// One volume's recent free space and its episode.
#[derive(Debug, Default)]
pub(crate) struct VolumePressure {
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
    pub(crate) fn resumed(episode: PressureEpisode, now: Reading) -> Self {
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

    pub(crate) fn episode(&self) -> Option<&PressureEpisode> {
        self.episode.as_ref().map(|episode| &episode.kept)
    }

    /// Records one reading of the volume.
    pub(crate) fn observe(&mut self, now: Reading, volume: &GitCheckoutVolume) -> PressureChange {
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
    pub(crate) fn fast_fall_per_hour(
        &self,
        at: Instant,
        volume: &GitCheckoutVolume,
    ) -> Option<u64> {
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
pub(crate) struct ReclaimableBuildOutputHint {
    pub(crate) project_id: String,
    pub(crate) path: String,
    pub(crate) size_bytes: u64,
}

/// The warning a lead receives: a title and a Markdown body, both saying what
/// is true at this reading.
#[cfg(test)]
pub(crate) fn warning_message(
    volume: &GitCheckoutVolume,
    fall_per_hour: Option<u64>,
    project_names: &[String],
) -> (String, String) {
    warning_message_with_candidates(volume, fall_per_hour, project_names, &[])
}

pub(crate) fn warning_message_with_candidates(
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

#[cfg(test)]
mod tests {
    use super::*;

    const DISK: u64 = 1000 * GIB;
    const MINUTE: Duration = Duration::from_secs(60);

    fn volume(free_gib: u64) -> GitCheckoutVolume {
        GitCheckoutVolume {
            id: "volume".into(),
            free_bytes: free_gib * GIB,
            total_bytes: DISK,
        }
    }

    /// Readings at whole minutes after a fixed start; `slept` minutes more
    /// pass on the clock that counts sleep.
    struct Clock {
        base: Instant,
        slept: u64,
    }

    impl Clock {
        fn new() -> Self {
            Self {
                base: Instant::now(),
                slept: 0,
            }
        }

        fn at(&self, minutes: u64) -> Reading {
            let awake = MINUTE * u32::try_from(minutes).unwrap();
            Reading {
                at: self.base + awake,
                since_boot: awake + MINUTE * u32::try_from(self.slept).unwrap(),
                wall_ms: 1_000_000 + i64::try_from(minutes + self.slept).unwrap() * 60_000,
            }
        }

        /// Readings every five minutes from `start`.
        fn read(
            &self,
            pressure: &mut VolumePressure,
            start: u64,
            free_gib: &[u64],
        ) -> Vec<PressureChange> {
            free_gib
                .iter()
                .enumerate()
                .map(|(index, free)| {
                    pressure.observe(self.at(start + index as u64 * 5), &volume(*free))
                })
                .collect()
        }
    }

    fn position(changes: &[PressureChange], wanted: PressureChange) -> Option<usize> {
        changes.iter().position(|change| *change == wanted)
    }

    #[test]
    fn low_free_space_opens_one_episode_at_once() {
        let clock = Clock::new();
        let mut pressure = VolumePressure::default();
        assert_eq!(
            clock.read(&mut pressure, 0, &[25]),
            [PressureChange::Unchanged]
        );
        assert_eq!(
            clock.read(&mut pressure, 5, &[19]),
            [PressureChange::Opened]
        );
        assert_eq!(
            pressure.episode(),
            Some(&PressureEpisode {
                opened_at_ms: clock.at(5).wall_ms,
                lowest_free_bytes: 19 * GIB,
            })
        );
        assert!(
            clock
                .read(&mut pressure, 10, &[18, 15, 25, 19])
                .iter()
                .all(|change| *change == PressureChange::Unchanged),
            "nothing reopens while the episode lasts"
        );
        assert_eq!(pressure.episode().unwrap().lowest_free_bytes, 15 * GIB);
    }

    #[test]
    fn a_steady_fall_toward_the_low_line_opens_an_episode_after_half_an_hour() {
        // 15 GiB an hour, 1.25 GiB every five minutes: from 120 GiB free the
        // line is more than 3 hours away for the whole hour.
        let clock = Clock::new();
        let mut pressure = VolumePressure::default();
        let free: Vec<u64> = (0..13).map(|step| 120 - step * 5 / 4).collect();
        assert_eq!(
            position(&clock.read(&mut pressure, 0, &free), PressureChange::Opened),
            None
        );
        // From 60 GiB, 53 GiB is left after half an hour: 33 GiB above the
        // line at 14 GiB an hour is under 3 hours.
        let mut pressure = VolumePressure::default();
        let free: Vec<u64> = (0..8).map(|step| 60 - step * 5 / 4).collect();
        assert_eq!(
            position(&clock.read(&mut pressure, 0, &free), PressureChange::Opened),
            Some(6),
            "the first reading half an hour after the first"
        );
        let mut fresh = VolumePressure::default();
        clock.read(&mut fresh, 0, &free[..7]);
        assert_eq!(
            fresh.fast_fall_per_hour(clock.at(30).at, &volume(free[6])),
            Some(14 * GIB)
        );
    }

    #[test]
    fn a_slow_fall_or_a_rise_is_not_falling_fast() {
        let clock = Clock::new();
        let mut slow = VolumePressure::default();
        // 4 GiB an hour.
        assert!(
            clock
                .read(
                    &mut slow,
                    0,
                    &[30, 30, 29, 29, 29, 28, 28, 28, 27, 27, 27, 26, 26]
                )
                .iter()
                .all(|change| *change == PressureChange::Unchanged)
        );
        let mut rising = VolumePressure::default();
        assert!(
            clock
                .read(&mut rising, 0, &[30, 25, 22, 30, 35, 40, 45])
                .iter()
                .all(|change| *change == PressureChange::Unchanged)
        );
    }

    #[test]
    fn an_episode_ends_an_hour_after_recovering_a_low_line_above_its_lowest_point() {
        let clock = Clock::new();
        let mut pressure = VolumePressure::default();
        assert_eq!(
            clock.read(&mut pressure, 0, &[15]),
            [PressureChange::Opened]
        );
        // Above the line but not yet 20 GiB above the lowest (10 GiB).
        assert!(
            clock
                .read(&mut pressure, 5, &[10, 25, 29])
                .iter()
                .all(|change| *change == PressureChange::Unchanged)
        );
        // 30 GiB is 20 GiB above the lowest; a dip restarts the hour.
        let mut free = vec![30; 6];
        free.push(28);
        free.extend([30; 13]);
        let changes = clock.read(&mut pressure, 20, &free);
        assert_eq!(
            position(&changes, PressureChange::Closed),
            Some(19),
            "an hour of readings after the dip ended"
        );
        assert_eq!(pressure.episode(), None);
        // Filling again, an hour later, is a new episode, even between the
        // line and twice it.
        let next = 20 + free.len() as u64 * 5 + 60;
        let refill: Vec<u64> = (0..8).map(|step| 38 - step * 5 / 4).collect();
        assert_eq!(
            position(
                &clock.read(&mut pressure, next, &refill),
                PressureChange::Opened
            ),
            Some(6)
        );
    }

    #[test]
    fn an_episode_ends_after_a_day_even_while_low() {
        let clock = Clock::new();
        let mut pressure = VolumePressure::default();
        assert_eq!(
            clock.read(&mut pressure, 0, &[10]),
            [PressureChange::Opened]
        );
        assert_eq!(
            clock.read(&mut pressure, 23 * 60, &[10]),
            [PressureChange::Unchanged]
        );
        assert_eq!(
            clock.read(&mut pressure, 24 * 60, &[10]),
            [PressureChange::Closed]
        );
        assert_eq!(
            clock.read(&mut pressure, 24 * 60 + 5, &[10]),
            [PressureChange::Opened]
        );
    }

    #[test]
    fn a_day_asleep_counts_toward_the_episode_but_not_toward_the_rate() {
        let mut clock = Clock::new();
        let mut pressure = VolumePressure::default();
        assert_eq!(
            clock.read(&mut pressure, 0, &[60]),
            [PressureChange::Unchanged]
        );
        // The host sleeps a day; the next reading is five awake minutes on.
        clock.slept = 24 * 60;
        assert_eq!(
            clock.read(&mut pressure, 5, &[10]),
            [PressureChange::Opened],
            "low at once, yet no rate from the 50 GiB a sleeping host can't have used"
        );
        assert_eq!(
            pressure.fast_fall_per_hour(clock.at(5).at, &volume(10)),
            None
        );
        clock.slept = 48 * 60;
        assert_eq!(
            clock.read(&mut pressure, 10, &[10]),
            [PressureChange::Closed]
        );
    }

    #[test]
    fn a_resumed_episode_keeps_its_age_and_lowest_point() {
        let clock = Clock::new();
        let kept = PressureEpisode {
            opened_at_ms: clock.at(0).wall_ms,
            lowest_free_bytes: 10 * GIB,
        };
        let mut pressure = VolumePressure::resumed(kept.clone(), clock.at(23 * 60));
        assert_eq!(
            clock.read(&mut pressure, 23 * 60, &[12]),
            [PressureChange::Unchanged]
        );
        assert_eq!(pressure.episode().unwrap().lowest_free_bytes, 10 * GIB);
        assert_eq!(
            clock.read(&mut pressure, 24 * 60, &[12]),
            [PressureChange::Closed]
        );
    }

    #[test]
    fn the_title_and_body_say_what_is_true_now() {
        let names = ["Dure".to_owned(), "Tools".to_owned()];
        let (title, body) = warning_message(&volume(65), Some(15 * GIB), &names);
        assert_eq!(title, "Disk space is falling fast on this host");
        assert_eq!(
            body,
            "Free space on the volume holding Dure, Tools is **65.0 GiB of 1000.0 GiB**. \
             It is falling about 15.0 GiB an hour, which reaches the 20.0 GiB line in about 3.0 hours. \
             Builds in these projects' worktrees fail with \"No space left on device\" when it runs out.\n\n\
             - `dure storage` shows which worktrees hold the build output; `--project ID` measures one project.\n\
             - `dure storage reclaim` lists eligible worktrees and build outputs. Add `--yes` to remove them. Branches and commits are kept.\n\n\
             This is the only warning until free space has recovered 20.0 GiB above its lowest point for an hour, or for 24 hours."
        );
        let (title, body) = warning_message(&volume(12), Some(15 * GIB), &names[..1]);
        assert_eq!(title, "Disk space is low on this host");
        assert!(body.starts_with(
            "Free space on the volume holding Dure is **12.0 GiB of 1000.0 GiB**, below the 20.0 GiB line. \
             It is still falling about 15.0 GiB an hour. Builds"
        ));
        let (title, body) = warning_message(&volume(25), None, &names[..1]);
        assert_eq!(title, "Disk space ran low on this host");
        assert!(body.starts_with(
            "Free space on the volume holding Dure is **25.0 GiB of 1000.0 GiB**. Builds"
        ));
    }

    #[test]
    fn falling_fast_warning_names_top_three_reclaimable_build_outputs_with_commands() {
        let names = ["Dure".to_owned()];
        let candidates = vec![
            ReclaimableBuildOutputHint {
                project_id: "dure".into(),
                path: "/repo/.worktrees/a/target".into(),
                size_bytes: 24 * GIB,
            },
            ReclaimableBuildOutputHint {
                project_id: "dure".into(),
                path: "/repo/.worktrees/b/target".into(),
                size_bytes: 12 * GIB,
            },
            ReclaimableBuildOutputHint {
                project_id: "tools".into(),
                path: "/tools/.worktrees/c/target".into(),
                size_bytes: 6 * GIB,
            },
            ReclaimableBuildOutputHint {
                project_id: "tools".into(),
                path: "/tools/.worktrees/d/target".into(),
                size_bytes: 2 * GIB,
            },
        ];
        let (title, body) =
            warning_message_with_candidates(&volume(54), Some(15 * GIB), &names, &candidates);
        assert_eq!(title, "Disk space is falling fast on this host");
        assert!(body.contains("**24.0 GiB** `/repo/.worktrees/a/target` — reclaim with `dure storage reclaim --project dure --yes`"));
        assert!(body.contains("**12.0 GiB** `/repo/.worktrees/b/target`"));
        assert!(body.contains("**6.0 GiB** `/tools/.worktrees/c/target` — reclaim with `dure storage reclaim --project tools --yes`"));
        assert!(
            !body.contains("/tools/.worktrees/d/target"),
            "only top three are listed"
        );
    }
}
