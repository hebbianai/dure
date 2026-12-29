//! Host processor load, memory pressure and physical memory readings shared by
//! Hmux and Dure's control plane (#4429, #4841, #4858, #4860).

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

    /// `unknown` where no load is read, as on Windows and Android.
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

/// How tight this computer's memory is before load spikes:
/// - macOS: share of physical RAM occupied by the VM compressor
///   (`compressor_page_count * page_size / hw.memsize`). Empirically, under 40%
///   is fine and ~50% is thrashing, so >= 45% is critical (#4858).
/// - Linux: `/proc/pressure/memory` `full avg10` percentage when PSI is enabled
///   (critical from 20.0).
/// - Other platforms: `unknown`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MemoryPressure {
    pub compressed_bytes: Option<u64>,
    pub physical_memory_bytes: Option<u64>,
    pub linux_full_avg10: Option<f64>,
}

impl MemoryPressure {
    #[must_use]
    pub fn read() -> Self {
        Self {
            compressed_bytes: macos_compressed_memory_bytes(),
            physical_memory_bytes: physical_memory_bytes(),
            linux_full_avg10: linux_memory_full_avg10(),
        }
    }

    #[must_use]
    pub fn compressor_share(&self) -> Option<f64> {
        let compressed = self.compressed_bytes?;
        let total = self.physical_memory_bytes.filter(|bytes| *bytes > 0)?;
        Some(compressed as f64 / total as f64)
    }

    #[must_use]
    pub fn level(&self) -> &'static str {
        if let Some(share) = self.compressor_share() {
            return if share < 0.40 {
                "normal"
            } else if share < 0.45 {
                "elevated"
            } else {
                "critical"
            };
        }
        if let Some(full) = self
            .linux_full_avg10
            .filter(|value| value.is_finite() && *value >= 0.0)
        {
            return if full < 5.0 {
                "normal"
            } else if full < 20.0 {
                "elevated"
            } else {
                "critical"
            };
        }
        "unknown"
    }
}

/// One shared reading of whether this computer is under critical processor load
/// or memory pressure, used by both the start queue and cloud offers (#4858).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputerLoad {
    pub processor: ProcessorLoad,
    pub memory: MemoryPressure,
}

impl ComputerLoad {
    #[must_use]
    pub fn read() -> Self {
        Self {
            processor: ProcessorLoad::read(),
            memory: MemoryPressure::read(),
        }
    }

    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.processor.level() == "critical" || self.memory.level() == "critical"
    }
}

#[cfg(all(unix, not(target_os = "android")))]
fn one_minute() -> Option<f64> {
    let mut load = [0.0_f64; 1];
    // SAFETY: getloadavg writes at most the explicitly supplied one f64.
    let count = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    (count == 1 && load[0].is_finite() && load[0] >= 0.0).then_some(load[0])
}

#[cfg(any(not(unix), target_os = "android"))]
fn one_minute() -> Option<f64> {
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

#[cfg(target_os = "macos")]
fn macos_compressed_memory_bytes() -> Option<u64> {
    const HOST_VM_INFO64: i32 = 4;

    /// Matches `<mach/vm_statistics.h>` `struct vm_statistics64` rev1 layout.
    #[repr(C, align(8))]
    #[derive(Default)]
    struct VmStatistics64Rev1 {
        free_count: u32,
        active_count: u32,
        inactive_count: u32,
        wire_count: u32,
        zero_fill_count: u64,
        reactivations: u64,
        pageins: u64,
        pageouts: u64,
        faults: u64,
        cow_faults: u64,
        lookups: u64,
        hits: u64,
        purges: u64,
        purgeable_count: u32,
        speculative_count: u32,
        decompressions: u64,
        compressions: u64,
        swapins: u64,
        swapouts: u64,
        compressor_page_count: u32,
        throttled_count: u32,
        external_page_count: u32,
        internal_page_count: u32,
        total_uncompressed_pages_in_compressor: u64,
    }

    unsafe extern "C" {
        static mach_task_self_: u32;
        fn mach_host_self() -> u32;
        fn mach_port_deallocate(task: u32, name: u32) -> i32;
        fn host_statistics64(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    }

    // SAFETY: sysconf reads immutable OS page size; Mach calls operate on a
    // zeroed `VmStatistics64Rev1` buffer whose size in `integer_t` words is
    // passed in `count`, and the returned host send right is deallocated.
    unsafe {
        let page_size = u64::try_from(libc::sysconf(libc::_SC_PAGESIZE)).ok()?;
        let host = mach_host_self();
        let mut stats = VmStatistics64Rev1::default();
        let mut count =
            (std::mem::size_of::<VmStatistics64Rev1>() / std::mem::size_of::<u32>()) as u32;
        let rc = host_statistics64(
            host,
            HOST_VM_INFO64,
            (&raw mut stats).cast::<i32>(),
            &raw mut count,
        );
        let _ = mach_port_deallocate(mach_task_self_, host);
        (rc == 0).then(|| u64::from(stats.compressor_page_count).saturating_mul(page_size))
    }
}

#[cfg(not(target_os = "macos"))]
fn macos_compressed_memory_bytes() -> Option<u64> {
    None
}

#[cfg(target_os = "linux")]
fn linux_memory_full_avg10() -> Option<f64> {
    let text = std::fs::read_to_string("/proc/pressure/memory").ok()?;
    parse_linux_memory_psi(&text)
}

#[cfg(not(target_os = "linux"))]
fn linux_memory_full_avg10() -> Option<f64> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_memory_psi(text: &str) -> Option<f64> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("full ") else {
            continue;
        };
        for field in rest.split_whitespace() {
            if let Some(raw) = field.strip_prefix("avg10=") {
                let value = raw.parse::<f64>().ok()?;
                return (value.is_finite() && value >= 0.0).then_some(value);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        ComputerLoad, MemoryPressure, ProcessorLoad, parse_linux_memory_psi, physical_memory_bytes,
    };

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

    #[test]
    fn host_reports_positive_memory_on_supported_platforms() {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        assert!(physical_memory_bytes().is_some_and(|bytes| bytes > 0));
    }

    #[test]
    fn macos_compressor_share_and_linux_psi_classify_memory_pressure() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let mac = |compressed_gib| {
            MemoryPressure {
                compressed_bytes: Some(compressed_gib * GIB),
                physical_memory_bytes: Some(48 * GIB),
                linux_full_avg10: None,
            }
            .level()
        };
        assert_eq!(mac(18), "normal");
        assert_eq!(mac(20), "elevated");
        assert_eq!(mac(22), "critical");
        assert_eq!(mac(25), "critical");
        assert_eq!(
            MemoryPressure {
                compressed_bytes: Some(10),
                physical_memory_bytes: Some(0),
                linux_full_avg10: None,
            }
            .level(),
            "unknown"
        );

        let psi = "some avg10=12.50 avg60=5.00 avg300=1.00 total=100\nfull avg10=18.25 avg60=4.00 avg300=0.50 total=40\n";
        assert_eq!(parse_linux_memory_psi(psi), Some(18.25));
        assert_eq!(
            MemoryPressure {
                compressed_bytes: None,
                physical_memory_bytes: None,
                linux_full_avg10: Some(18.25),
            }
            .level(),
            "elevated"
        );
        assert_eq!(
            MemoryPressure {
                compressed_bytes: None,
                physical_memory_bytes: None,
                linux_full_avg10: Some(20.0),
            }
            .level(),
            "critical"
        );
        assert_eq!(
            MemoryPressure {
                compressed_bytes: None,
                physical_memory_bytes: None,
                linux_full_avg10: Some(2.0),
            }
            .level(),
            "normal"
        );

        let busy = ComputerLoad {
            processor: ProcessorLoad {
                one_minute: Some(1.0),
                logical_cores: Some(8),
            },
            memory: MemoryPressure {
                compressed_bytes: Some(24 * GIB),
                physical_memory_bytes: Some(48 * GIB),
                linux_full_avg10: None,
            },
        };
        assert!(busy.is_busy());
    }
}
