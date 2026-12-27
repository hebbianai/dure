//! How this hub reaches the sidebar's remote boxes once its screen is gone
//! (#1246): what the screen last told of them, as a [`KeptFile`] of its own.
//!
//! It holds addresses, accounts and key paths, and never a secret
//! (`dure_phone_hub::box_access`). So it lives apart from the kept sidebar
//! (`kept_layout.rs`), which phones' catalogs are made of. Each sidebar the
//! screen publishes replaces it whole, so a box that is gone or that moved is
//! not reached by what was told before. Starting over deletes the file before the
//! broken home is set aside, where nothing would.
//!
//! A backend from before this file knows nothing of it. One that hosts in
//! between leaves it as it was, until the screen publishes to this one again.

use super::kept_file::{Kept, KeptFile};
use crate::backend_log::event::OwnFile;
use dure_phone_hub::box_access::BoxAccess;
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::own_boxes::KnownBoxes;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub(super) type KeptBoxes = KeptFile<Vec<BoxAccess>>;

const VERSION: u16 = 1;

/// How the hub reaches a box itself: by what is kept of it at that moment, and only
/// while a phone is paired. What is kept for one that may still pair is for nobody
/// yet. A phone list that can't be read counts as one with a phone, as everywhere.
pub(super) struct BoxesOfPhones {
    pub(super) boxes: Arc<KeptBoxes>,
    pub(super) phones: Option<Arc<DeviceRegistry>>,
}

impl KnownBoxes for BoxesOfPhones {
    fn access(&self, box_id: &str) -> Option<BoxAccess> {
        let phones = self.phones.as_ref()?.recorded();
        if matches!(phones, Ok(Some(list)) if list.devices.is_empty()) {
            return None;
        }
        let mut boxes = self.boxes.value().into_iter();
        boxes.find(|access| access.id == box_id)
    }
}

#[derive(Serialize)]
struct WrittenFile<'a> {
    box_access_version: u16,
    boxes: &'a [BoxAccess],
}

#[derive(Deserialize)]
struct ReadFile {
    box_access_version: u16,
    boxes: Vec<serde_json::Value>,
}

impl Kept for Vec<BoxAccess> {
    const FILE: &'static str = "box-access.json";
    const LOGGED_AS: OwnFile = OwnFile::ServerRoutes;
    /// The screen tells it in one control message.
    const MAX_FILE_BYTES: u64 = dure_phone_hub::screen_link::wire::MAX_CONTROL_BYTES as u64;
    /// A server that moved is never reached where it was.
    const OLDER_IS_GOOD: bool = false;

    fn nothing() -> Self {
        Vec::new()
    }

    fn read(file: &[u8]) -> Result<(Self, bool), &'static str> {
        let file: ReadFile =
            serde_json::from_slice(file).map_err(|_| "the record is not readable")?;
        if file.box_access_version != VERSION {
            return Err("the record has another version");
        }
        let told = file.boxes.len();
        let boxes: Self = file
            .boxes
            .into_iter()
            .filter_map(|one| serde_json::from_value(one).ok())
            .collect();
        let whole = boxes.len() == told;
        Ok((boxes, whole))
    }

    fn write(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(&WrittenFile {
            box_access_version: VERSION,
            boxes: self,
        })
    }
}
