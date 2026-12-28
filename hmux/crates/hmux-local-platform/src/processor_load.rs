//! How busy this computer's processors are: Hmux's one measure of it.

/// The system's one-minute load, compared with the logical cores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessorLoad {
    pub one_minute: Option<f64>,
    pub logical_cores: Option<usize>,
}

impl ProcessorLoad {
    #[must_use]
    pub fn read() -> Self {
        Self {
            one_minute: one_minute(),
            logical_cores: std::thread::available_parallelism()
                .ok()
                .map(std::num::NonZeroUsize::get),
        }
    }

    #[must_use]
    pub fn per_core(&self) -> Option<f64> {
        self.one_minute
            .filter(|load| load.is_finite() && *load >= 0.0)
            .zip(self.logical_cores.filter(|cores| *cores > 0))
            .map(|(load, cores)| load / cores as f64)
    }

    /// `unknown` where the system tells no load, as on Windows.
    #[must_use]
    pub fn level(&self) -> &'static str {
        match self.per_core() {
            Some(value) if value <= 1.0 => "normal",
            Some(value) if value <= 2.0 => "elevated",
            Some(_) => "critical",
            None => "unknown",
        }
    }
}

#[cfg(unix)]
fn one_minute() -> Option<f64> {
    let mut load = [0.0_f64; 1];
    // SAFETY: getloadavg writes at most the explicitly supplied one f64.
    let count = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    (count == 1 && load[0].is_finite() && load[0] >= 0.0).then_some(load[0])
}

#[cfg(not(unix))]
fn one_minute() -> Option<f64> {
    None
}

/// Physical memory reported by the operating system, where available.
#[cfg(target_os = "macos")]
#[must_use]
pub fn physical_memory_bytes() -> Option<u64> {
    let mut bytes = 0_u64;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: hw.memsize writes one u64 into the supplied output buffer.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == std::mem::size_of::<u64>() && bytes > 0).then_some(bytes)
}

/// Physical memory reported by the operating system, where available.
#[cfg(target_os = "linux")]
#[must_use]
pub fn physical_memory_bytes() -> Option<u64> {
    // SAFETY: sysconf reads process-global immutable configuration values.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    // SAFETY: same as above.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(pages)
        .ok()?
        .checked_mul(u64::try_from(page_size).ok()?)
}

/// Physical memory reported by the operating system, where available.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[must_use]
pub fn physical_memory_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::ProcessorLoad;

    #[test]
    fn more_than_two_waiting_processes_per_core_are_critical() {
        let level = |one_minute| {
            ProcessorLoad {
                one_minute,
                logical_cores: Some(4),
            }
            .level()
        };
        assert_eq!(level(Some(4.0)), "normal");
        assert_eq!(level(Some(8.0)), "elevated");
        assert_eq!(level(Some(8.1)), "critical");
        assert_eq!(level(None), "unknown");
        assert_eq!(
            ProcessorLoad {
                one_minute: Some(f64::NAN),
                logical_cores: Some(4),
            }
            .level(),
            "unknown"
        );
        assert_eq!(
            ProcessorLoad {
                one_minute: Some(1.0),
                logical_cores: Some(0),
            }
            .level(),
            "unknown"
        );
    }
}
