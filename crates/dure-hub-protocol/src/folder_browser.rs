//! The directory listing exchanged while the phone chooses a folder on a hub.
//!
//! Files are deliberately omitted. This screen only chooses an agent working
//! directory, and directory-only listings keep the frame bounded in large
//! folders.

use crate::frame::{self, FrameError};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

pub const HUB_FOLDER_BROWSER_VERSION: u16 = 1;
pub const MAX_FOLDER_BROWSER_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubFolderBrowserResult {
    pub hub_folder_browser_version: u16,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub entries: Vec<FolderEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl HubFolderBrowserResult {
    #[must_use]
    pub fn opened(path: impl Into<String>, entries: Vec<FolderEntry>) -> Self {
        Self {
            hub_folder_browser_version: HUB_FOLDER_BROWSER_VERSION,
            ok: true,
            path: Some(path.into()),
            entries,
            detail: None,
            code: None,
        }
    }

    #[must_use]
    pub fn refused(detail: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            hub_folder_browser_version: HUB_FOLDER_BROWSER_VERSION,
            ok: false,
            path: None,
            entries: Vec::new(),
            detail: Some(detail.into()),
            code: Some(code.into()),
        }
    }
}

pub fn encode(result: &HubFolderBrowserResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_FOLDER_BROWSER_BYTES)
}

pub fn read<R: Read>(reader: &mut R) -> Result<HubFolderBrowserResult, DocumentError> {
    DOCUMENT.read(reader, MAX_FOLDER_BROWSER_BYTES)
}

const DOCUMENT: Document = Document {
    name: "folder list",
    field: "hub_folder_browser_version",
    version: HUB_FOLDER_BROWSER_VERSION,
    unreadable: "Could not read the folder list",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_round_trips() {
        let result = HubFolderBrowserResult::opened(
            "/Users/me",
            vec![FolderEntry {
                name: "dev".to_string(),
                path: "/Users/me/dev".to_string(),
            }],
        );
        let framed = encode(&result).expect("encode");
        assert_eq!(read(&mut framed.as_slice()).expect("read"), result);
    }

    #[test]
    fn newer_document_is_refused() {
        let framed = frame::encode(
            &serde_json::json!({
                "hub_folder_browser_version": HUB_FOLDER_BROWSER_VERSION + 1
            }),
            MAX_FOLDER_BROWSER_BYTES,
        )
        .expect("encode");
        assert!(matches!(
            read(&mut framed.as_slice()),
            Err(DocumentError::UnsupportedVersion { .. })
        ));
    }
}
