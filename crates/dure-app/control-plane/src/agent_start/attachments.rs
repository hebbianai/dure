//! A saved composer reference enters Work through its existing uploader.
//! Run still uses the reference as its provider prompt attachment.
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use dure_team::file::{MAX_FILE_BYTES, MAX_PART_BYTES};
use dure_team::host::Reply;
use dure_team::id::{AgentRef, AttachmentId, ClientId, HomeId, ResourceId};
use sha2::{Digest, Sha256};

use crate::BackendDispatchError;
use crate::team::{Beginning, Decided, Opened, Who};

pub(super) fn validate(paths: &[String]) -> Result<(), BackendDispatchError> {
    for path in paths {
        let metadata = std::fs::metadata(path).map_err(|_| super::invalid())?;
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            return Err(super::invalid());
        }
    }
    Ok(())
}

pub(super) async fn keep(
    opened: &Opened,
    home: &HomeId,
    conversation: &ResourceId,
    agent: &AgentRef,
    client: &ClientId,
    paths: &[String],
) -> Result<Vec<AttachmentId>, BackendDispatchError> {
    let mut kept = Vec::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        let path = Path::new(path);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(super::invalid)?
            .to_owned();
        let path = path.to_owned();
        let data = tokio::task::spawn_blocking(move || {
            let file = std::fs::File::open(path)?;
            if !file.metadata()?.is_file() {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            let mut data = Vec::new();
            file.take(MAX_FILE_BYTES + 1).read_to_end(&mut data)?;
            Ok::<_, std::io::Error>(data)
        })
        .await
        .map_err(|_| super::invalid())?
        .map_err(|_| super::invalid())?;
        let begin = Beginning {
            who: Who::Person {
                present: BTreeSet::from([agent.clone()]),
            },
            conversation: conversation.clone(),
            name,
            client_id: ClientId::new(format!("{}-file-{index}", client.as_str()))
                .map_err(|_| super::invalid())?,
            bytes: data.len() as u64,
            sha256: format!("{:x}", Sha256::digest(&data)),
        };
        let upload = match opened.begin_upload(begin).map_err(|_| super::invalid())? {
            Decided::Done(upload) => upload,
            _ => return Err(super::invalid()),
        };
        let mut offset = 0;
        for part in data.chunks(MAX_PART_BYTES) {
            offset = match opened.upload_part(&upload, offset, part) {
                Ok(offset) => offset,
                Err(_) => {
                    opened.cancel_upload(&upload);
                    return Err(super::invalid());
                }
            };
        }
        match opened
            .end_upload(home, &upload)
            .await
            .map_err(|_| super::invalid())?
        {
            Decided::Done(Reply::Uploaded { attachment }) => kept.push(attachment),
            _ => return Err(super::invalid()),
        }
    }
    Ok(kept)
}
