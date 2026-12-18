//! Ends the route an attachment takes when the command goes.
//!
//! OpenSSH ends its `ProxyCommand` whenever it leaves by itself, and an
//! attachment that follows an SSH config alias does the same here. Its SSH
//! connection lives in this process, and a process that returns or is ended
//! by a signal drops nothing: a closed terminal would leave the proxy to
//! notice by itself, and its profile behind. Only a kill can't be answered.
//! The proxy then sees its input end, as OpenSSH's would.

use hmux_ssh_transport::end_routes;
use std::io::{self, Read as _};
use std::os::fd::IntoRawFd as _;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::thread;

/// Where the handler writes the signal it got. Open for the command's life.
static NOTES: AtomicI32 = AtomicI32::new(-1);
/// Whether a signal is ending the command.
static SIGNALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn note_signal(signal: libc::c_int) {
    let Ok(note) = u8::try_from(signal) else {
        return;
    };
    // SAFETY: `write` is async-signal-safe and reads one byte of this frame.
    // The socket is empty, so it returns at once; a second signal's note is
    // lost only once the first is being answered.
    unsafe {
        libc::write(
            NOTES.load(Ordering::Relaxed),
            std::ptr::from_ref(&note).cast(),
            1,
        );
    }
}

/// Held while a command's route may run: the route ends when this is dropped.
pub(crate) struct RouteEnd(());

impl RouteEnd {
    /// Also ends the route before a hang-up, an interrupt, a quit or a
    /// termination ends the command, as each would without it. One the command
    /// was started to ignore (`nohup`) stays ignored.
    pub(crate) fn with_command() -> io::Result<Self> {
        let (mut read, write) = UnixStream::pair()?;
        NOTES.store(write.into_raw_fd(), Ordering::Relaxed);
        thread::Builder::new()
            .name("hmux-ssh-route-end".to_string())
            .spawn(move || {
                let mut note = [0_u8; 1];
                if read.read_exact(&mut note).is_ok() {
                    SIGNALLED.store(true, Ordering::SeqCst);
                    end_routes();
                    let signal = libc::c_int::from(note[0]);
                    // SAFETY: both only name a signal; the default action of
                    // each signal handled here is to end the process.
                    unsafe {
                        libc::signal(signal, libc::SIG_DFL);
                        libc::raise(signal);
                    }
                }
            })?;
        for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM] {
            // SAFETY: the handler is async-signal-safe. A process this command
            // starts gets the default action back when it runs its program.
            unsafe {
                let before = libc::signal(signal, note_signal as *const () as libc::sighandler_t);
                if before == libc::SIG_IGN {
                    libc::signal(signal, libc::SIG_IGN);
                }
            }
        }
        Ok(Self(()))
    }
}

impl Drop for RouteEnd {
    fn drop(&mut self) {
        end_routes();
        // The attachment only failed because a signal ended its route: the
        // signal ends the command, not that failure.
        while SIGNALLED.load(Ordering::SeqCst) {
            thread::park();
        }
    }
}
