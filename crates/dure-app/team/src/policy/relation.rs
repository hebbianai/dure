//! Relation rows: the only place a grant is written down.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::id::{DeviceId, PrincipalId, RelationId, RoleName};
use crate::resource::ResourceRef;

/// "This subject holds this role on this object." Membership is a row too,
/// so who is in a conversation and who may read it cannot diverge.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelationRow {
    pub id: RelationId,
    pub subject: Subject,
    pub role: RoleName,
    pub object: ResourceRef,
    #[serde(default, skip_serializing_if = "Condition::is_empty")]
    pub condition: Condition,
}

/// Who a row is for: one principal, or everyone holding a role on an object.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Subject {
    Principal { id: PrincipalId },
    Set(SetRef),
}

/// The principals that hold `role` on `object` by a row of their own. Sets
/// are one level deep: a row whose subject is a set makes nobody a member of
/// another set.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetRef {
    pub object: ResourceRef,
    pub role: RoleName,
}

/// What must hold for a row to count. A field this build does not know is
/// kept and never satisfied, so an older build reads a narrower row as
/// narrower still and never as wider.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    /// When present, only these devices of the subject may use the row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<DeviceId>>,
    #[serde(flatten)]
    pub unknown: BTreeMap<String, serde_json::Value>,
}

impl Condition {
    pub fn is_empty(&self) -> bool {
        self.expires_at_ms.is_none() && self.devices.is_none() && self.unknown.is_empty()
    }

    /// Whether the row counts at `now_ms` for a request made on `device`.
    pub fn holds(&self, now_ms: i64, device: Option<&DeviceId>) -> bool {
        if !self.unknown.is_empty() {
            return false;
        }
        if self.expires_at_ms.is_some_and(|expires| expires <= now_ms) {
            return false;
        }
        match (&self.devices, device) {
            (None, _) => true,
            (Some(allowed), Some(device)) => allowed.contains(device),
            (Some(_), None) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_this_build_does_not_know_is_kept_and_never_satisfied() {
        let condition: Condition =
            serde_json::from_str(r#"{"expiresAtMs": 2000, "onlyOnWeekdays": true}"#)
                .expect("an unknown field decodes");
        assert!(!condition.holds(1000, None));
        let written = serde_json::to_value(&condition).expect("encodes");
        assert_eq!(written["onlyOnWeekdays"], serde_json::Value::Bool(true));
    }

    #[test]
    fn a_condition_ends_at_its_expiry_and_binds_to_its_devices() {
        let device = DeviceId::new("mdev-1").expect("valid");
        let other = DeviceId::new("mdev-2").expect("valid");
        let condition = Condition {
            expires_at_ms: Some(2000),
            devices: Some(vec![device.clone()]),
            unknown: BTreeMap::new(),
        };
        assert!(condition.holds(1999, Some(&device)));
        assert!(!condition.holds(2000, Some(&device)));
        assert!(!condition.holds(1999, Some(&other)));
        assert!(!condition.holds(1999, None));
    }
}
