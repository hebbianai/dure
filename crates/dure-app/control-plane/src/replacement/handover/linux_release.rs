//! The installed CLI's install.json already names the digests of its binaries.
//! The release signer adds install.json.sig beside it in the backend payload.
use std::fs::File;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use serde_json::Value;

use crate::{LocalExecutableIdentity, executable_digest, private_record};

fn release_key() -> Option<PublicKey> {
    let config: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../src-tauri/tauri.conf.json"
    )))
    .ok()?;
    let bytes = STANDARD
        .decode(config["plugins"]["updater"]["pubkey"].as_str()?)
        .ok()?;
    PublicKey::decode(std::str::from_utf8(&bytes).ok()?).ok()
}

fn read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = private_record::open_for_read(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == metadata.len()).then_some(bytes)
}

pub(super) fn verify(pid: u32, installed: &LocalExecutableIdentity) -> Option<()> {
    // Open the running image directly. Its device and inode must be the
    // same ones the connected peer proved, even if the install path moves.
    let executable = File::open(format!("/proc/{pid}/exe")).ok()?;
    let metadata = executable.metadata().ok()?;
    let expected = installed.file_identity()?;
    if metadata.dev() != expected.device || metadata.ino() != expected.inode {
        return None;
    }
    let root = installed.executable_path.parent()?.parent()?;
    verify_manifest(root, executable, &release_key()?)
}

fn verify_manifest(root: &Path, executable: File, key: &PublicKey) -> Option<()> {
    let encoded = read(&root.join("install.json.sig"), 4096)?;
    let signature = STANDARD
        .decode(std::str::from_utf8(&encoded).ok()?.trim())
        .ok()?;
    let signature = Signature::decode(std::str::from_utf8(&signature).ok()?).ok()?;
    let bytes = read(&root.join("install.json"), 64 * 1024)?;
    key.verify(&bytes, &signature, false).ok()?;
    let manifest: Value = serde_json::from_slice(&bytes).ok()?;
    if manifest["schemaVersion"] != 3
        || manifest["buildId"].as_str()? != root.file_name()?.to_str()?
        || manifest["controlPlaneCommand"] != "dure-control-plane"
    {
        return None;
    }
    let digest = manifest["bundle"]["controlPlane"]["digest"].as_str()?;
    (digest == executable_digest(executable).ok()?).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // A disposable updater key and its prehashed signature over these exact bytes.
    const KEY: &str = "RWQBAgMEBQYHCHeyqaRi/09ACbzMc9UgMRsz5AO53WlCd0P5+2jTrdft";
    const MANIFEST: &str = r#"{"schemaVersion":3,"buildId":"0.3.9+fixture","controlPlaneCommand":"dure-control-plane","bundle":{"controlPlane":{"digest":"10e08a419e850eba1ebba18fdd28eb7ec1b7e8baa9bcc3b973e2b8891ec726be"}}}"#;
    const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKUlVRQkFnTUVCUVlIQ0lmekZ1K1RWY2VFRU95OEVVbVlVdks0M3RYb0YvVmZaNHZFZFM2Um5VU091TTFKa09OZlBaVitlS0w0NmUxU3hzZVVvV2tvcDNkZFJaOEJvZnU3d3c0PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxCWZpbGU6aW5zdGFsbC5qc29uCkovQkhSL1JJbXlkZkF5azk0YlJuVUNmbEtQSVl6dlpuVHhncndsYkpBeGRzSWp4YnBMVWZ3S2kyc2pyY1NubVo2a0kyekxXblI3aitReDRzcXVEOER3PT0K";

    #[test]
    fn the_signed_installation_and_the_running_bytes_must_agree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("0.3.9+fixture");
        fs::create_dir(&root).unwrap();
        let program = root.join("backend");
        let manifest = root.join("install.json");
        let signature = root.join("install.json.sig");
        let key = PublicKey::from_base64(KEY).unwrap();
        let check = |key: &PublicKey| verify_manifest(&root, File::open(&program).unwrap(), key);
        fs::write(&program, "backend").unwrap();
        fs::write(&manifest, MANIFEST).unwrap();
        assert_eq!(check(&key), None);
        fs::write(&signature, SIGNATURE).unwrap();
        assert_eq!(check(&key), Some(()));
        assert_eq!(check(&release_key().unwrap()), None);
        fs::write(&program, "another backend").unwrap();
        assert_eq!(check(&key), None);
        fs::write(&program, "backend").unwrap();
        fs::write(&manifest, format!("{MANIFEST} ")).unwrap();
        assert_eq!(check(&key), None);
        fs::write(&manifest, MANIFEST).unwrap();
        fs::write(&signature, "invalid").unwrap();
        assert_eq!(check(&key), None);
    }
}
