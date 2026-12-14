//! What the operations of every capability share on the backend wire: a
//! request body parsed strictly at the capability's schema version, the
//! capability's own refusal codes, the clock, and new random IDs.

use std::fmt::Write as _;

use dure_app::DomainStoreErrorV1;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{BackendDispatchError, now_ms};

/// One capability's schema version and refusal codes.
pub(crate) struct CapabilityWire {
    pub(crate) schema_version: u16,
    /// A body that isn't one of the capability's requests.
    pub(crate) request_invalid: &'static str,
    /// The store failed under it.
    pub(crate) store_failed: &'static str,
    /// An answer that couldn't be encoded.
    pub(crate) receipt_invalid: &'static str,
}

impl CapabilityWire {
    pub(crate) fn parse<T: DeserializeOwned>(
        &self,
        body: &Value,
    ) -> Result<T, BackendDispatchError> {
        serde_json::from_value(body.clone()).map_err(|_| self.request_invalid())
    }

    pub(crate) fn schema(&self, version: u16) -> Result<(), BackendDispatchError> {
        if version == self.schema_version {
            Ok(())
        } else {
            Err(self.request_invalid())
        }
    }

    pub(crate) fn request_invalid(&self) -> BackendDispatchError {
        BackendDispatchError::terminal(self.request_invalid)
    }

    pub(crate) fn store_error(&self, error: DomainStoreErrorV1) -> BackendDispatchError {
        match error {
            DomainStoreErrorV1::InvalidRecord { .. } => self.request_invalid(),
            _ => self.store_failed.into(),
        }
    }

    pub(crate) fn encode(&self, value: &impl Serialize) -> Result<Value, BackendDispatchError> {
        serde_json::to_value(value).map_err(|_| self.receipt_invalid.into())
    }
}

pub(crate) fn clock() -> Result<i64, BackendDispatchError> {
    now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))
}

/// 128 random bits as 32 lowercase hex digits.
pub(crate) fn random_id() -> Result<String, BackendDispatchError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| BackendDispatchError::from("backend_entropy_unavailable"))?;
    let mut value = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(value, "{byte:02x}");
    }
    Ok(value)
}
