//! Disk-pressure episode tracking and warning copy (#3323: separate test
//! program so the control-plane library stays within its source budget).

use std::time::{Duration, Instant};

use dure_control_plane::storage_pressure::{
    PressureChange, PressureEpisode, Reading, ReclaimableBuildOutputHint, VolumePressure,
    warning_message, warning_message_with_candidates,
};
use dure_git_checkout::GitCheckoutVolume;

const GIB: u64 = 1024 * 1024 * 1024;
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
