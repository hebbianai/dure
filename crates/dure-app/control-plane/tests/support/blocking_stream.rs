//! Synchronous process fixtures use the backend transport on both platforms.
//! A thread can hold many subscriptions, so they share one I/O driver.
use dure_backend_client::local_stream::LocalStream;
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

thread_local! {
    static IO: tokio::runtime::Runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all().build().unwrap();
}

pub struct BlockingStream {
    stream: LocalStream,
    pub read_timeout: Option<Duration>,
}

impl BlockingStream {
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let stream = IO.with(|io| io.block_on(LocalStream::connect(path)))?;
        Ok(Self {
            stream,
            read_timeout: None,
        })
    }
}

impl Read for BlockingStream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        IO.with(|io| {
            io.block_on(async {
                let read = self.stream.read(bytes);
                match self.read_timeout {
                    Some(limit) => tokio::time::timeout(limit, read).await?,
                    None => read.await,
                }
            })
        })
    }
}

impl Write for BlockingStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        IO.with(|io| io.block_on(self.stream.write(bytes)))
    }

    fn flush(&mut self) -> io::Result<()> {
        IO.with(|io| io.block_on(self.stream.flush()))
    }
}
