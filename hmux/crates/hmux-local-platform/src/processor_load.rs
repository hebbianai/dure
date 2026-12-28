//! Host processor load and physical memory readings shared by Hmux and Dure's
//! control plane (#4429, #4841, #4858, #4860).

/// The system's one-minute load, compared with its logical cores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessorLoad {
    pub one_minute: Option<f64>,
    pub logical_cores: Option<usize>,
}

impl ProcessorLoad {
    #[must_use]
    pub fn read() -> Self {
        Self {
            one_minute: one_minute_load(),
            logical_cores: std::thread::available_parallelism()
                .ok()
                .map(std::num::NonZeroUsize::get),
        }
    }

    #[must_use]
    pub fn per_core(&self) -> Option<f64> {
        self.one_minute
            .zip(self.logical_cores)
            .filter(|&(_, cores)| cores > 0)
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

#[cfg(all(unix, not(target_os = "android")))]
fn one_minute_load() -> Option<f64> {
    let mut load = [0.0_f64; 1];
    // SAFETY: getloadavg writes at most the explicitly supplied one f64.
    let count = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    (count == 1 && load[0].is_finite() && load[0] >= 0.0).then_some(load[0])
}

#[cfg(any(not(unix), target_os = "android"))]
fn one_minute_load() -> Option<f64> {
    None
}

/// Total physical memory on this host in bytes, when the OS reports it.
#[cfg(target_os = "macos")]
#[must_use]
pub fn physical_memory_bytes() -> Option<u64> {
    let (mut bytes, mut size) = (0_u64, std::mem::size_of::<u64>());
    // SAFETY: `hw.memsize` writes one u64 into `bytes` with no input buffer.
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

#[cfg(target_os = "linux")]
#[must_use]
pub fn physical_memory_bytes() -> Option<u64> {
    // SAFETY: sysconf reads process-global immutable configuration values.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    // SAFETY: same as above.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let total = u64::try_from(pages)
        .ok()?
        .checked_mul(u64::try_from(page_size).ok()?)?;
    (total > 0).then_some(total)
}

#[cfg(windows)]
#[must_use]
pub fn physical_memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: `MEMORYSTATUSEX` is a plain C struct where zero-initialization is valid.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?;
    // SAFETY: `status` is valid for writes and its `dwLength` matches its size.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
#[must_use]
pub fn physical_memory_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::{ProcessorLoad, physical_memory_bytes};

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
    }

    #[test]
    fn host_reports_positive_memory_on_supported_platforms() {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        assert!(physical_memory_bytes().is_some_and(|bytes| bytes > 0));
    }
}
