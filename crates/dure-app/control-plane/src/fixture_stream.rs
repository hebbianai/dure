//! The same addresses and transports as the drivers under test.
use std::path::{Path, PathBuf};

use dure_backend_client::local_stream::{LocalListener, LocalStream};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

pub(crate) fn endpoint(root: &Path, name: impl AsRef<str>) -> PathBuf {
    crate::backend_runtime_root::endpoint_in(root, "", name.as_ref())
}

pub(crate) async fn accepted(listener: &LocalListener) -> LocalStream {
    listener.accept().await.unwrap().check().await.unwrap()
}

pub(crate) async fn pair() -> (LocalStream, LocalStream) {
    let root = tempfile::tempdir().unwrap();
    let address = endpoint(root.path(), "pair.sock");
    let listener = LocalListener::bind(&address).unwrap();
    let mut client = LocalStream::connect(&address).await.unwrap();
    // Named pipes identify the client on the first byte. Consume it here
    // so that either side can speak first in the test.
    client.write_u8(0).await.unwrap();
    let mut server = accepted(&listener).await;
    assert_eq!(server.read_u8().await.unwrap(), 0);
    (client, server)
}
