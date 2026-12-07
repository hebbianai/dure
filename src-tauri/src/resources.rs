//! 시스템 자원 표본 — 상태 표시줄 '자원 관리자' 위젯이 읽는 유일한 출처.
//!
//! CPU는 두 표본 사이의 차이라, `System`을 프로세스 수명 동안 살려 둔다.
//! 매번 새로 만들면 첫 표본에는 비교 대상이 없어 0%나 100%가 나온다.
//!
//! 디스크는 워크스페이스 폴더의 크기(`du`)가 아니라 그 폴더가 놓인 볼륨의
//! 여유/전체 용량이다. 폴더 크기는 큰 저장소에서 수 초가 걸려 상태 표시줄이
//! 매 갱신마다 디스크를 훑게 되고, 정작 사용자가 알고 싶은 "이 디스크가
//! 얼마나 남았나"는 볼륨 쪽 숫자다.

use std::sync::Mutex;

use serde::Serialize;
use sysinfo::{Disks, System};

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemResources {
    /// 전체 코어 평균 사용률(0~100).
    pub cpu_percent: f32,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    /// 요청한 경로가 놓인 볼륨. 경로를 못 찾으면 가장 긴 마운트가 아니라
    /// 아무 값도 주지 않는다 — 엉뚱한 볼륨의 숫자는 없느니만 못하다.
    /// The widget keeps sysinfo's figure on purpose, the one Finder shows. The
    /// low-disk notice and the backend's warning instead read the space this
    /// account can use (`dure_git_checkout::checkout_volume`), so the line
    /// they share is drawn from one number.
    pub disk_free_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
}

/// Free and total bytes of the volume holding one path, for the low-disk
/// notice.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VolumeSpace {
    pub free_bytes: u64,
    pub total_bytes: u64,
}

static SYSTEM: Mutex<Option<System>> = Mutex::new(None);

fn volume_for(path: &str) -> Option<(u64, u64)> {
    volume_in(&Disks::new_with_refreshed_list().ok()?, path)
}

/// The volume holding each path, in order, for the low-disk notice: the space
/// this account can use, as `dure_git_checkout::checkout_volume` reads it for
/// the backend's low-disk warning too, so the line they share is drawn from
/// one number. It reads no CPU counters, so a periodic check cannot skew the
/// status-bar widget's next CPU delta.
pub fn volume_spaces(paths: &[String]) -> Vec<Option<VolumeSpace>> {
    paths
        .iter()
        .map(|path| {
            dure_git_checkout::checkout_volume(std::path::Path::new(path)).map(|volume| {
                VolumeSpace {
                    free_bytes: volume.free_bytes,
                    total_bytes: volume.total_bytes,
                }
            })
        })
        .collect()
}

/// 경로를 담고 있는 마운트 중 가장 긴(=가장 구체적인) 것을 고른다.
/// `/Users/me/x`는 `/`와 `/Users` 양쪽에 매치될 수 있고, 답은 후자다.
fn volume_in(disks: &Disks, path: &str) -> Option<(u64, u64)> {
    let mut best: Option<(usize, u64, u64)> = None;
    for disk in disks.iter() {
        let mount = disk.mount_point().to_string_lossy().into_owned();
        if !path.starts_with(&mount) {
            continue;
        }
        let len = mount.len();
        if best.is_none_or(|(best_len, _, _)| len > best_len) {
            best = Some((len, disk.available_space(), disk.total_space()));
        }
    }
    best.map(|(_, free, total)| (free, total))
}

/// 한 번의 표본. 호출 간격은 호출자(위젯 폴링)가 정한다 — sysinfo는 CPU
/// 갱신 사이에 최소 간격을 권하는데, 위젯은 그보다 훨씬 느리게 부른다.
pub fn sample(path: Option<&str>) -> SystemResources {
    let mut guard = match SYSTEM.lock() {
        Ok(guard) => guard,
        // 표본 하나 때문에 앱을 죽이지 않는다 — 다음 호출이 다시 시도한다.
        Err(poisoned) => poisoned.into_inner(),
    };
    if guard.is_none() {
        // 만들지 못하면 다음 호출이 다시 시도한다.
        *guard = System::new().ok();
    }
    let (cpu_percent, memory_used_bytes, memory_total_bytes) = match guard.as_mut() {
        Some(system) => {
            system.refresh_cpu_usage();
            system.refresh_memory();
            (
                system.global_cpu_usage(),
                system.used_memory(),
                system.total_memory(),
            )
        }
        None => (0.0, 0, 0),
    };
    drop(guard);

    let (disk_free_bytes, disk_total_bytes) = match path.and_then(volume_for) {
        Some((free, total)) => (Some(free), Some(total)),
        None => (None, None),
    };
    SystemResources {
        cpu_percent,
        memory_used_bytes,
        memory_total_bytes,
        disk_free_bytes,
        disk_total_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_reports_memory_and_bounded_cpu() {
        let first = sample(None);
        assert!(first.memory_total_bytes > 0);
        assert!(first.memory_used_bytes <= first.memory_total_bytes);
        // 첫 표본은 비교 대상이 없어 0일 수 있지만 범위는 지켜야 한다.
        assert!((0.0..=100.0 * num_cpus_upper_bound()).contains(&first.cpu_percent));
    }

    #[test]
    fn volume_spaces_answer_each_path_in_order() {
        let root = std::env::temp_dir().to_string_lossy().into_owned();
        let spaces = volume_spaces(&[root, "\u{0}not-a-path".to_owned()]);
        assert_eq!(spaces.len(), 2);
        assert!(spaces[0].is_some_and(|space| space.free_bytes <= space.total_bytes));
        assert!(spaces[1].is_none());
    }

    #[test]
    fn unknown_path_yields_no_disk_numbers() {
        // 존재하지 않는 마운트에 대해 아무 볼륨이나 고르면 안 된다.
        let sampled = sample(Some("\u{0}not-a-path"));
        assert!(sampled.disk_free_bytes.is_none());
        assert!(sampled.disk_total_bytes.is_none());
    }

    /// global_cpu_usage는 0~100이지만, 플랫폼에 따라 합산 값이 잠깐
    /// 넘칠 수 있어 상한을 넉넉히 둔다.
    fn num_cpus_upper_bound() -> f32 {
        2.0
    }
}
