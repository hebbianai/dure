// Compile the JSON-RPC socket client with its tests in a separate test program (#3323).
// The nested module keeps the library's test names for existing filters.
mod backend_runtime_root {
    use std::path::{Path, PathBuf};

    #[cfg(unix)]
    pub(crate) fn endpoint_in(address_root: &Path, directory: &str, name: &str) -> PathBuf {
        address_root.join(directory).join(name)
    }

    #[cfg(windows)]
    pub(crate) fn endpoint_in(address_root: &Path, directory: &str, name: &str) -> PathBuf {
        use dure_backend_client::local_stream::BACKEND_PIPES;
        use sha2::{Digest, Sha256};

        const NAME_DIGEST_HEX: usize = 32;
        let mut digest = Sha256::new_with_prefix(address_root.as_os_str().as_encoded_bytes());
        for part in [directory, name] {
            digest.update([0]);
            digest.update(part.as_bytes());
        }
        let digest = format!("{:x}", digest.finalize());
        format!("{BACKEND_PIPES}{}", &digest[..NAME_DIGEST_HEX]).into()
    }
}

#[path = "../src/fixture_stream.rs"]
#[allow(dead_code, reason = "pair is used by other tests")]
mod fixture_stream;

#[path = "../src/json_rpc_socket_client.rs"]
#[allow(
    dead_code,
    reason = "the library uses the parts these tests don't read"
)]
mod client;

mod json_rpc_socket_client {
    mod tests;
}
