//! Takes the screens that dial the hub on Windows.

use super::LinkStream;
use super::hub::{HELLO_LIMIT, MAX_UNNAMED};
use hmux_local_platform::transport::windows_named_pipe::WindowsNamedPipeListener;
use hmux_local_platform::transport::{TransportError, TransportInterrupt};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long it rests after a connection it could not take.
const ACCEPT_REST: Duration = Duration::from_millis(100);

/// Holds the pipe's name until it is dropped.
pub struct LinkListener {
    interrupt: Arc<dyn TransportInterrupt>,
    accepting: Option<JoinHandle<()>>,
}

impl LinkListener {
    /// Serves the pipe at `address`, whose name must be free. Each connection
    /// goes to `serve`, on a thread of its own, once it is known to come from a
    /// program of this account with the same rights. Any other is closed.
    ///
    /// # Errors
    /// When something serves that name, or the pipe can't be made.
    pub fn start(
        address: &Path,
        serve: impl Fn(LinkStream) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = WindowsNamedPipeListener::bind(address).map_err(|error| match error {
            TransportError::Io { source, .. } => source,
            other => io::Error::other(other),
        })?;
        Ok(Self {
            interrupt: listener.interrupt_handle(),
            accepting: Some(std::thread::Builder::new().spawn(move || accept(listener, serve))?),
        })
    }

    /// Whether it takes nobody any more.
    #[must_use]
    pub fn is_over(&self) -> bool {
        self.accepting.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for LinkListener {
    fn drop(&mut self) {
        self.interrupt.interrupt();
        if let Some(accepting) = self.accepting.take() {
            let _ = accepting.join();
        }
    }
}

fn accept(
    mut listener: WindowsNamedPipeListener,
    serve: impl Fn(LinkStream) + Send + Sync + 'static,
) {
    let serve = Arc::new(serve);
    // Held once here, and once for each connection that has yet to say a word.
    let unchecked = Arc::new(());
    loop {
        let client = match listener.accept_before(None) {
            Ok(client) => client,
            Err(TransportError::Interrupted) => return,
            Err(_) => {
                std::thread::sleep(ACCEPT_REST);
                continue;
            }
        };
        if Arc::strong_count(&unchecked) > MAX_UNNAMED {
            continue;
        }
        let (serve, waits) = (Arc::clone(&serve), Arc::clone(&unchecked));
        // Without a thread for it the connection closes, and the app dials again.
        let _ = std::thread::Builder::new().spawn(move || {
            let checked = client.into_stream_before(Instant::now() + HELLO_LIMIT);
            drop(waits);
            if let Ok(stream) = checked {
                serve(stream);
            }
        });
    }
}
