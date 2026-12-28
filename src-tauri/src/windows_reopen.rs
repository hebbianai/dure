//! A duplicate Windows launch can ask the owner to show its main window.
//! The message-only window lives on the app thread even while main is closed.

use std::path::Path;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

#[cfg(windows)]
pub(crate) use native::{listen, notify};

/// The claim is per home as well as per channel. Keep paths out of the
/// window class and its name below Windows' 256-character limit.
pub(crate) fn listener_name(
    channel: &str,
    root: &Path,
    is_set: impl Fn(&str) -> bool,
) -> Option<String> {
    // The QA runner can use even the stable channel.
    let qa = ["DURE_QA_LAYER", "HEBBIAN_QA_LAYER", "DURE_QA_APP_CHANNEL"]
        .into_iter()
        .any(is_set);
    let development = channel.strip_prefix("dev-").is_some_and(|s| !s.is_empty());
    if qa || (channel != crate::app_channel::STABLE_CHANNEL && !development) {
        return None;
    }
    let home = Sha256::digest(root.as_os_str().as_encoded_bytes());
    Some(format!("Dure.Reopen.{channel}.{home:x}"))
}

/// An owner may still be starting. Discovery and the one send share the
/// same deadline. Never grant ASFW_ANY (u32::MAX) or retry a timed-out send.
/// Windows refuses the grant when this launch has no right to the foreground
/// itself. The owner then still shows its window, and Windows decides whether
/// it gets the focus.
fn request<W>(
    limit: Duration,
    mut find: impl FnMut() -> Option<(W, u32)>,
    allow: impl FnOnce(u32),
    send: impl FnOnce(W, u32),
) {
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Some((window, pid)) = find() {
            if pid == 0 || pid == u32::MAX {
                return;
            }
            allow(pid);
            let remaining = limit.saturating_sub(start.elapsed()).as_millis() as u32;
            if remaining > 0 {
                send(window, remaining);
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(25).min(limit.saturating_sub(start.elapsed())));
    }
}

/// The UI callback must never block. One pending request suffices to show
/// the window, including when a person clicks the shortcut several times.
fn receive(tx: &mpsc::Sender<()>, wparam: usize, lparam: isize) -> bool {
    wparam == 0 && lparam == 0 && tx.try_send(()).is_ok()
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::sync::OnceLock;
    use windows::core::{Error, Result, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{E_UNEXPECTED, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, FindWindowExW,
        GetWindowThreadProcessId, RegisterClassW, SendMessageTimeoutW, HWND_MESSAGE,
        SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, WM_APP, WNDCLASSW,
    };

    const SHOW: u32 = WM_APP + 1;
    static REQUESTS: OnceLock<mpsc::Sender<()>> = OnceLock::new();

    pub(crate) fn notify(name: &str) {
        notify_with(name, |pid| {
            // SAFETY: Only the specific process ID returned for this window is passed.
            let _ = unsafe { AllowSetForegroundWindow(pid) };
        });
    }

    fn notify_with(name: &str, allow: impl FnOnce(u32)) {
        let class = HSTRING::from(name);
        request(
            Duration::from_secs(2),
            || {
                // SAFETY: The class is NUL-terminated and lives through the lookup.
                let window =
                    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, &class, None) }.ok()?;
                let mut pid = 0;
                // SAFETY: pid is writable, and a stale window simply fails the lookup.
                unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
                Some((window, pid))
            },
            allow,
            |window, timeout| {
                let flags = SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
                // SAFETY: The message carries no pointers or data and needs no result buffer.
                unsafe {
                    SendMessageTimeoutW(window, SHOW, WPARAM(0), LPARAM(0), flags, timeout, None)
                };
            },
        );
    }

    unsafe extern "system" fn on_message(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == SHOW {
            let accepted = REQUESTS
                .get()
                .is_some_and(|tx| receive(tx, wparam.0, lparam.0));
            return LRESULT(accepted as isize);
        }
        // SAFETY: Forward exactly the callback arguments Windows supplied.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    /// The UI thread owns this window until it exits. Its usual message
    /// loop dispatches SHOW even when there are no visible workspace windows.
    pub(crate) fn listen(name: &str) -> Result<mpsc::Receiver<()>> {
        let class = HSTRING::from(name);
        // SAFETY: A null name borrows this process's executable module.
        let instance = unsafe { GetModuleHandleW(None) }?.into();
        let registration = WNDCLASSW {
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            lpfnWndProc: Some(on_message),
            ..Default::default()
        };
        // SAFETY: The class name lives through registration and the callback is static.
        if unsafe { RegisterClassW(&registration) } == 0 {
            return Err(Error::from_thread());
        }
        let (tx, rx) = mpsc::channel(1);
        REQUESTS
            .set(tx)
            .map_err(|_| Error::new(E_UNEXPECTED, "Already listening for launches"))?;
        // SAFETY: The class belongs to this module and HWND_MESSAGE creates a message-only window.
        unsafe {
            CreateWindowExW(
                Default::default(),
                &class,
                None,
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )
        }?;
        Ok(rx)
    }

    #[test]
    fn the_message_window_reports_its_owner_and_delivers_one_request() {
        let name = format!("Dure.Reopen.Test.{}", std::process::id());
        let mut requests = listen(&name).unwrap();
        // Exercise real lookup and delivery without changing desktop focus.
        notify_with(&name, |pid| {
            assert_eq!(pid, std::process::id());
        });
        assert_eq!(requests.try_recv(), Ok(()));
        assert!(requests.try_recv().is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_name_separates_channels_and_homes_without_exposing_paths() {
        let name =
            |channel, root: &str| listener_name(channel, Path::new(root), |_| false).unwrap();
        let stable = name("stable", "first-home");
        assert_eq!(stable, name("stable", "first-home"));
        assert_ne!(stable, name("dev-work", "first-home"));
        assert_ne!(stable, name("stable", "other-home"));
        assert!(!stable.contains("first-home"));
    }

    #[test]
    fn only_interactive_stable_and_development_launches_participate() {
        let root = Path::new("home");
        for channel in ["stable", "dev-work"] {
            assert!(listener_name(channel, root, |_| false).is_some());
            for marker in ["DURE_QA_LAYER", "HEBBIAN_QA_LAYER", "DURE_QA_APP_CHANNEL"] {
                assert!(listener_name(channel, root, |key| key == marker).is_none());
            }
        }
        for channel in ["qa-run", "dev-", "release-work", "other"] {
            assert!(listener_name(channel, root, |_| false).is_none());
        }
    }

    #[test]
    fn the_foreground_grant_precedes_one_empty_signal_taken_once() {
        let (tx, mut rx) = mpsc::channel(1);
        let granted = Cell::new(None);
        request(
            Duration::from_secs(2),
            || Some(("window", 42)),
            |pid| {
                granted.set(Some(pid));
            },
            |window, timeout| {
                assert_eq!(granted.get(), Some(42));
                assert_eq!(window, "window");
                assert!((1..=2000).contains(&timeout));
                assert!(receive(&tx, 0, 0));
            },
        );
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(rx.try_recv().is_err());
        assert!(!receive(&tx, 1, 0));
        assert!(!receive(&tx, 0, 1));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_second_start_without_a_listener_ends_without_a_grant_or_signal() {
        let start = Instant::now();
        request(
            Duration::from_millis(10),
            || None::<((), u32)>,
            |_| panic!("no listener to grant"),
            |_, _| panic!("no listener to signal"),
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn an_owner_that_is_still_starting_gets_only_the_remaining_time() {
        let mut attempts = 0;
        let mut sent = false;
        request(
            Duration::from_secs(2),
            || {
                attempts += 1;
                (attempts == 2).then_some(((), 42))
            },
            |_| {},
            |_, remaining| {
                assert!((1..2000).contains(&remaining));
                sent = true;
            },
        );
        assert_eq!(attempts, 2);
        assert!(sent);
    }

    #[test]
    fn a_window_without_an_owner_gets_no_grant_and_no_signal() {
        for pid in [0, u32::MAX] {
            request(
                Duration::from_secs(2),
                || Some(((), pid)),
                |_| panic!("no owner to grant"),
                |_, _| panic!("no owner to signal"),
            );
        }
    }
}
