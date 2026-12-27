//! The lifetime and private pages of an answer kept until a chosen time.
use super::{Duration, Held, LASTS_MS, SecretRefusal, wipe_bytes};

pub(super) const MAX_MS: i64 = 7 * 24 * LASTS_MS;

#[derive(Clone, Copy)]
pub(super) struct Deadline {
    pub(super) at_ms: i64,
    by: Duration,
}

impl Deadline {
    pub(super) fn new(clock: &Held, at_ms: i64) -> Result<Self, SecretRefusal> {
        let elapsed = clock.elapsed();
        let span = at_ms.saturating_sub(clock.now_ms());
        if elapsed.is_zero() || !(1..=MAX_MS).contains(&span) {
            return Err(SecretRefusal::UnsupportedLifetime);
        }
        Ok(Self {
            at_ms,
            by: elapsed + Duration::from_millis(span as u64),
        })
    }

    pub(super) fn check(self, clock: &Held) -> Result<(), &'static str> {
        if self.at_ms <= clock.now_ms() || self.left_ms(clock.elapsed()) == 0 {
            return Err("settled");
        }
        Ok(())
    }

    pub(super) fn left_ms(self, elapsed: Duration) -> i64 {
        if elapsed.is_zero() {
            return 0;
        }
        i64::try_from(self.by.saturating_sub(elapsed).as_millis()).unwrap_or(i64::MAX)
    }
}

/// Own a separate mapping so protection and wiping touch only this value.
/// Locking and dump exclusion are best effort, never process-wide.
#[cfg(unix)]
pub(super) struct Pages(&'static mut [u8]);

#[cfg(unix)]
impl Pages {
    pub(super) fn new(text: &str) -> Option<Self> {
        let len = text.len();
        if len == 0 {
            return None;
        }
        // SAFETY: a fresh, private, writable mapping of at least len bytes.
        // Its only reference stays inside Pages until the mapping is unmapped.
        unsafe {
            let ptr = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_ANON | libc::MAP_PRIVATE,
                -1,
                0,
            );
            if ptr == libc::MAP_FAILED {
                return None;
            }
            if ptr.is_null() {
                libc::munmap(ptr, len);
                return None;
            }
            libc::mlock(ptr, len);
            #[cfg(target_os = "linux")]
            libc::madvise(ptr, len, libc::MADV_DONTDUMP);
            let bytes = std::slice::from_raw_parts_mut(ptr.cast::<u8>(), len);
            bytes.copy_from_slice(text.as_bytes());
            Some(Self(bytes))
        }
    }

    pub(super) fn text(&self) -> &str {
        std::str::from_utf8(self.0).unwrap_or_default()
    }
}

#[cfg(unix)]
impl Drop for Pages {
    fn drop(&mut self) {
        let bytes = std::mem::take(&mut self.0);
        wipe_bytes(bytes);
        // SAFETY: the complete original mapping, never used again. Unmapping
        // also releases any page lock.
        unsafe {
            libc::munmap(bytes.as_mut_ptr().cast(), bytes.len());
        }
    }
}

// This crate cannot reach windows-sys for VirtualLock. These bytes are
// wiped on release but can be paged out or included in a crash dump.
#[cfg(windows)]
pub(super) struct Pages(Box<[u8]>);

#[cfg(windows)]
impl Pages {
    pub(super) fn new(text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let mut bytes = vec![0; text.len()].into_boxed_slice();
        bytes.copy_from_slice(text.as_bytes());
        Some(Self(bytes))
    }

    pub(super) fn text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

#[cfg(windows)]
impl Drop for Pages {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

type Write = tokio::task::JoinHandle<Result<(), crate::team::PersonalError>>;
pub(super) type OnEnd = Box<dyn FnOnce(super::Ended, i64) -> Write + Send>;
pub(in crate::phone_hub) struct Receipt(pub(super) Option<Write>);

impl Receipt {
    pub(super) async fn saved(self) -> Result<bool, super::BackendDispatchError> {
        if let Some(write) = self.0 {
            write
                .await
                .map_err(|_| super::refused("settled"))?
                .map_err(super::personal_error)?;
        }
        Ok(true)
    }
}

/// Queue the write from any thread. A take-back waits for its receipt only
/// after both the holder and the device registry have let go.
pub(super) fn recorder(
    opened: &crate::team::Opened,
) -> impl FnOnce(super::ResourceId) -> OnEnd + use<> {
    let workspace = opened.clone();
    let runtime = tokio::runtime::Handle::current();
    move |message| {
        Box::new(move |end, at| {
            runtime.spawn(async move { workspace.end_wait(message, end, at).await })
        })
    }
}
