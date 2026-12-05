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
//! 24 hours old. The next trigger after that opens a new episode. Rates and
//! waits use a monotonic clock, so a wall-clock step neither triggers nor
//! resets them.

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

/// What opened an episode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PressureTrigger {
    Low,
    FallingFast,
}

/// One volume's open episode, as it is kept across restarts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PressureEpisode {
    /// Wall-clock start: names the episode's Messages and dates it across a
    /// restart.
    pub(crate) opened_at_ms: i64,
    pub(crate) trigger: PressureTrigger,
    pub(crate) lowest_free_bytes: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PressureChange {
    Unchanged,
    Opened,
    Closed,
}

/// One reading: when, on the monotonic clock and the wall clock, and how
/// much was free.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reading {
    pub(crate) at: Instant,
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
    opened: Instant,
    /// Since when free space has been recovered and not falling.
    calm_since: Option<Instant>,
}

impl VolumePressure {
    /// An episode that was open before the control plane restarted stays
    /// open, its age carried over from the wall clock once.
    pub(crate) fn resumed(episode: PressureEpisode, now: Reading) -> Self {
        let age_ms = u64::try_from(now.wall_ms.saturating_sub(episode.opened_at_ms)).unwrap_or(0);
        let opened = now
            .at
            .checked_sub(Duration::from_millis(age_ms))
            .unwrap_or(now.at);
        Self {
            readings: VecDeque::new(),
            episode: Some(OpenEpisode {
                kept: episode,
                opened,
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
            let trigger = if volume.is_low() {
                PressureTrigger::Low
            } else if falling_fast {
                PressureTrigger::FallingFast
            } else {
                return PressureChange::Unchanged;
            };
            self.episode = Some(OpenEpisode {
                kept: PressureEpisode {
                    opened_at_ms: now.wall_ms,
                    trigger,
                    lowest_free_bytes: volume.free_bytes,
                },
                opened: now.at,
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
            Some(episode.calm_since.unwrap_or(now.at))
        } else {
            None
        };
        let calm_long_enough = episode
            .calm_since
            .is_some_and(|since| now.at.duration_since(since) >= CALM_PERIOD);
        if calm_long_enough || now.at.duration_since(episode.opened) >= MAX_EPISODE {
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

/// The warning a lead receives: a title and its Markdown body, which say
/// what is true at this reading.
pub(crate) fn warning_message(
    trigger: PressureTrigger,
    volume: &GitCheckoutVolume,
    fall_per_hour: Option<u64>,
    project_names: &[String],
) -> (String, String) {
    let title = match trigger {
        PressureTrigger::Low => "Disk space is low on this host",
        PressureTrigger::FallingFast => "Disk space is falling fast on this host",
    };
    let line = volume.low_line();
    let mut body = format!(
        "Free space on the volume holding {} is **{} of {}**",
        project_names.join(", "),
        gib(volume.free_bytes),
        gib(volume.total_bytes),
    );
    let falling = fall_per_hour.filter(|per_hour| *per_hour > 0);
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
    body.push_str(&format!(
        " Builds in these projects' worktrees fail with \"No space left on device\" when it runs out.\n\n\
         - `dure storage` shows which worktrees hold the build output.\n\
         - `dure storage reclaim --yes` removes the finished worktrees Dure created; branches and commits are kept.\n\n\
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

    /// Readings every five minutes from `start` minutes after `base`.
    struct Clock {
        base: Instant,
    }

    impl Clock {
        fn new() -> Self {
            Self {
                base: Instant::now(),
            }
        }

        fn at(&self, minutes: u64) -> Reading {
            Reading {
                at: self.base + MINUTE * u32::try_from(minutes).unwrap(),
                wall_ms: 1_000_000 + i64::try_from(minutes).unwrap() * 60_000,
            }
        }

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
                trigger: PressureTrigger::Low,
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
        assert_eq!(
            pressure.episode().unwrap().trigger,
            PressureTrigger::FallingFast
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
    fn a_resumed_episode_keeps_its_age_and_lowest_point() {
        let clock = Clock::new();
        let kept = PressureEpisode {
            opened_at_ms: clock.at(0).wall_ms,
            trigger: PressureTrigger::Low,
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
    fn the_warning_says_what_is_true_now() {
        let names = ["Dure".to_owned(), "Tools".to_owned()];
        let (title, body) = warning_message(
            PressureTrigger::FallingFast,
            &volume(65),
            Some(15 * GIB),
            &names,
        );
        assert_eq!(title, "Disk space is falling fast on this host");
        assert_eq!(
            body,
            "Free space on the volume holding Dure, Tools is **65.0 GiB of 1000.0 GiB**. \
             It is falling about 15.0 GiB an hour, which reaches the 20.0 GiB line in about 3.0 hours. \
             Builds in these projects' worktrees fail with \"No space left on device\" when it runs out.\n\n\
             - `dure storage` shows which worktrees hold the build output.\n\
             - `dure storage reclaim --yes` removes the finished worktrees Dure created; branches and commits are kept.\n\n\
             This is the only warning until free space has recovered 20.0 GiB above its lowest point for an hour, or for 24 hours."
        );
        let (title, body) = warning_message(
            PressureTrigger::FallingFast,
            &volume(12),
            Some(15 * GIB),
            &names[..1],
        );
        assert_eq!(title, "Disk space is falling fast on this host");
        assert!(body.starts_with(
            "Free space on the volume holding Dure is **12.0 GiB of 1000.0 GiB**, below the 20.0 GiB line. \
             It is still falling about 15.0 GiB an hour. Builds"
        ));
        let (_, body) = warning_message(PressureTrigger::Low, &volume(25), None, &names[..1]);
        assert!(body.starts_with(
            "Free space on the volume holding Dure is **25.0 GiB of 1000.0 GiB**. Builds"
        ));
    }
}
