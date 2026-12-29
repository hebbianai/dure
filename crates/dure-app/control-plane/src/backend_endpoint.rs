use std::path::{Path, PathBuf};

#[cfg(windows)]
use dure_backend_client::local_stream::BACKEND_PIPES;
#[cfg(windows)]
use sha2::{Digest, Sha256};

#[cfg(unix)]
/// The socket `name` of the runtime `directory` below an address root.
pub(crate) fn endpoint_in(address_root: &Path, directory: &str, name: &str) -> PathBuf {
    address_root.join(directory).join(name)
}

#[cfg(windows)]
const NAME_DIGEST_HEX: usize = 32;

#[cfg(windows)]
/// The pipe `name` of the runtime `directory` below an address root, which
/// nobody but this account knows. The pipe's own name doesn't show it.
pub(crate) fn endpoint_in(address_root: &Path, directory: &str, name: &str) -> PathBuf {
    let mut digest = Sha256::new_with_prefix(address_root.as_os_str().as_encoded_bytes());
    for part in [directory, name] {
        digest.update([0]);
        digest.update(part.as_bytes());
    }
    pipe_named(digest)
}

#[cfg(windows)]
pub(super) fn pipe_named(digest: Sha256) -> PathBuf {
    let digest = format!("{:x}", digest.finalize());
    format!("{BACKEND_PIPES}{}", &digest[..NAME_DIGEST_HEX]).into()
}
