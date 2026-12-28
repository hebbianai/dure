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
            .zip(self.logical_cores)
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
    }
}
