//! The link's socket for tests, on each system.

use super::LinkStream;
use std::path::{Path, PathBuf};

/// Where a test's hub can listen: in `folder`, or a pipe of its own.
#[cfg(unix)]
#[must_use]
pub fn address(folder: &Path, name: &str) -> PathBuf {
    folder.join(name)
}

/// Where a test's hub can listen: in `folder`, or a pipe of its own.
#[cfg(windows)]
#[must_use]
pub fn address(_folder: &Path, name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(
        r"\\.\pipe\dure-link-test-{}-{next}-{name}",
        std::process::id()
    )
    .into()
}

/// Takes connections while it lives.
pub struct Listening {
    #[cfg(windows)]
    _listener: super::LinkListener,
}

/// Hands each connection at `address` to `serve`, on a thread of its own.
#[must_use]
pub fn listen(address: &Path, serve: impl Fn(LinkStream) + Send + Sync + 'static) -> Listening {
    #[cfg(unix)]
    {
        let listener = std::os::unix::net::UnixListener::bind(address).unwrap();
        let serve = std::sync::Arc::new(serve);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let serve = std::sync::Arc::clone(&serve);
                std::thread::spawn(move || serve(stream.unwrap()));
            }
        });
        Listening {}
    }
    #[cfg(windows)]
    Listening {
        _listener: super::LinkListener::start(address, serve).unwrap(),
    }
}

/// Two ends of one connection that said nothing yet.
#[must_use]
pub fn pair() -> (LinkStream, LinkStream) {
    #[cfg(unix)]
    return LinkStream::pair().unwrap();
    #[cfg(windows)]
    {
        use std::io::{Read as _, Write as _};
        let address = address(Path::new(""), "pair");
        let (taken, accepted) = std::sync::mpsc::channel();
        let _listening = listen(&address, move |stream| taken.send(stream).unwrap());
        let mut client = LinkStream::connect(&address).unwrap();
        // Windows names a client only once it said something.
        client.write_all(&[0]).unwrap();
        let mut server = accepted.recv().unwrap();
        server.read_exact(&mut [0]).unwrap();
        (server, client)
    }
}
