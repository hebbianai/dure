pub(crate) fn unix_process_alive(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false;
    }
    // SAFETY: kill with signal 0 only checks process existence.
    if unsafe { libc::kill(raw, 0) } != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        && let Some(end) = stat.rfind(')')
        && stat.as_bytes().get(end + 2) == Some(&b'Z')
    {
        return false;
    }
    true
}

pub(crate) struct KillOnDrop(pub(crate) u32);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(raw) = i32::try_from(self.0)
            && raw > 0
        {
            // SAFETY: best-effort cleanup of fixture descendant.
            unsafe {
                libc::kill(raw, libc::SIGKILL);
            }
        }
    }
}
