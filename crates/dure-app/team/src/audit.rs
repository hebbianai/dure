//! The audit log: who did what to which resource, and whether it was
//! allowed, as a chain of hashes.
//!
//! Every entry carries the hash of the one before it, so an entry that was
//! changed, removed or put between two others breaks the chain from there
//! on. [`verify`] finds where. `testdata/audit-v1.json` is the contract of
//! what is hashed.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::id::{Action, DeviceId, HomeId, PrincipalId};
use crate::policy::DenyReason;
use crate::resource::{ResourceRef, Scope};

/// How long one reader, writer or refusal is recorded once: five minutes.
/// The same thing done again within the same window writes no second
/// entry.
pub const AUDIT_WINDOW_MS: i64 = 5 * 60 * 1_000;

/// The most denials recorded for one asker in one window. Each one names
/// what was asked for, so whoever is denied chooses what is written:
/// without a bound, asking for one thing after another that does not exist
/// would fill the log. What is denied past the bound is denied all the
/// same, and not recorded until the next window.
pub const MAX_DENIALS_RECORDED: usize = 20;

/// What the first entry of a log names as the hash before it.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The first line of what is hashed. A change to what is hashed changes it.
const FORM: &str = "dure.team.audit/v1";

/// One thing that was asked of a host, and how it was decided.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecord {
    pub at_ms: i64,
    /// Who it was asked as: a person, or the agent a backend spoke for.
    pub principal: PrincipalId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceId>,
    /// The backend it came through, when the transport proved one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<HomeId>,
    /// The people an agent was working for, besides its owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub for_whom: Vec<PrincipalId>,
    pub action: Action,
    pub resource: ResourceRef,
    /// Why it was denied. Absent for what was allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denied: Option<DenyReason>,
}

impl AuditRecord {
    /// Whether two records say the same of everything but the time: what a
    /// second entry within one window would only repeat.
    pub fn repeats(&self, other: &Self) -> bool {
        let timeless = |record: &Self| Self {
            at_ms: 0,
            ..record.clone()
        };
        timeless(self) == timeless(other)
    }
}

/// One record in its place in the chain.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    /// Its place: one more than the entry before it, from one.
    pub seq: u64,
    /// The hash of the entry before it, or [`GENESIS`] for the first.
    pub previous_hash: String,
    /// The SHA-256, in lowercase hex, of this entry's place, the hash
    /// before it and its record.
    pub hash: String,
    #[serde(flatten)]
    pub record: AuditRecord,
}

/// When the window that holds `now_ms` began.
pub fn window_start(now_ms: i64) -> i64 {
    now_ms - now_ms.rem_euclid(AUDIT_WINDOW_MS)
}

/// Puts a record in its place after the entry whose hash is
/// `previous_hash`.
pub fn seal(seq: u64, previous_hash: &str, record: AuditRecord) -> AuditEntry {
    AuditEntry {
        seq,
        previous_hash: previous_hash.to_string(),
        hash: hash_of(seq, previous_hash, &record),
        record,
    }
}

/// What is hashed: one line for the form, and one for each field in a
/// fixed order. No id, name or hash holds a line break, a comma or a
/// slash, so no two records read the same.
fn hash_of(seq: u64, previous_hash: &str, record: &AuditRecord) -> String {
    let absent = "-";
    let scope = match &record.resource.scope {
        Scope::Organization(id) => format!("organization:{id}"),
        Scope::Home(id) => format!("home:{id}"),
    };
    let for_whom: Vec<&str> = record.for_whom.iter().map(PrincipalId::as_str).collect();
    let denied = record.denied.map(|reason| {
        serde_json::to_value(reason)
            .ok()
            .and_then(|name| name.as_str().map(str::to_string))
            .unwrap_or_default()
    });
    let lines = [
        FORM.to_string(),
        seq.to_string(),
        previous_hash.to_string(),
        record.at_ms.to_string(),
        record.principal.to_string(),
        record
            .device
            .as_ref()
            .map_or(absent, DeviceId::as_str)
            .to_string(),
        record
            .home
            .as_ref()
            .map_or(absent, HomeId::as_str)
            .to_string(),
        for_whom.join(","),
        record.action.to_string(),
        format!("{scope}/{}/{}", record.resource.kind, record.resource.id),
        denied.as_deref().unwrap_or(absent).to_string(),
    ];
    Sha256::digest(lines.join("\n").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Where a chain does not hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Broken {
    /// The entry is not the one after the entry before it: one is missing,
    /// or one was put between.
    Sequence { seq: u64 },
    /// The entry does not name the hash of the entry before it.
    Chain { seq: u64 },
    /// The entry's hash is not the hash of what it says.
    Hash { seq: u64 },
}

/// Checks that `entries` are one unbroken run of the chain, each as it was
/// written. `after` is the entry just before them; without it they begin
/// the log.
pub fn verify(entries: &[AuditEntry], after: Option<&AuditEntry>) -> Result<(), Broken> {
    let mut seq = after.map_or(0, |entry| entry.seq);
    let mut previous = after.map_or(GENESIS, |entry| entry.hash.as_str());
    for entry in entries {
        if entry.seq != seq + 1 {
            return Err(Broken::Sequence { seq: entry.seq });
        }
        if entry.previous_hash != previous {
            return Err(Broken::Chain { seq: entry.seq });
        }
        if entry.hash != hash_of(entry.seq, &entry.previous_hash, &entry.record) {
            return Err(Broken::Hash { seq: entry.seq });
        }
        seq = entry.seq;
        previous = &entry.hash;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{OrgId, ResourceId, ResourceKind};

    fn record(at_ms: i64, action: &str) -> AuditRecord {
        AuditRecord {
            at_ms,
            principal: PrincipalId::new("prn-theo").expect("valid"),
            device: None,
            home: None,
            for_whom: Vec::new(),
            action: Action::new(action).expect("valid"),
            resource: ResourceRef::new(
                Scope::Organization(OrgId::new("org-harbor").expect("valid")),
                ResourceKind::new("conversation").expect("valid"),
                ResourceId::new("general").expect("valid"),
            ),
            denied: None,
        }
    }

    fn chain(count: u64) -> Vec<AuditEntry> {
        let mut entries: Vec<AuditEntry> = Vec::new();
        for seq in 1..=count {
            let previous = entries
                .last()
                .map_or(GENESIS.to_string(), |entry| entry.hash.clone());
            entries.push(seal(
                seq,
                &previous,
                record(seq as i64, "conversation.read"),
            ));
        }
        entries
    }

    #[test]
    fn a_chain_holds_from_its_beginning_and_from_any_entry_of_it() {
        let entries = chain(5);
        assert_eq!(verify(&entries, None), Ok(()));
        assert_eq!(verify(&[], None), Ok(()));
        assert_eq!(verify(&entries[2..], Some(&entries[1])), Ok(()));
        // A run that does not begin the log needs the entry before it.
        assert_eq!(
            verify(&entries[2..], None),
            Err(Broken::Sequence { seq: 3 })
        );
        assert_eq!(
            verify(&entries[3..], Some(&entries[1])),
            Err(Broken::Sequence { seq: 4 })
        );
    }

    #[test]
    fn a_changed_removed_or_added_entry_breaks_the_chain_where_it_is() {
        let entries = chain(5);
        // What an entry says was changed, and its hash left as it was.
        let mut changed = entries.clone();
        changed[2].record.action = Action::new("message.post").expect("valid");
        assert_eq!(verify(&changed, None), Err(Broken::Hash { seq: 3 }));
        // Changed and hashed again: the entry after it no longer follows.
        let again = seal(3, &entries[1].hash, changed[2].record.clone());
        changed[2] = again;
        assert_eq!(verify(&changed, None), Err(Broken::Chain { seq: 4 }));

        let mut removed = entries.clone();
        removed.remove(2);
        assert_eq!(verify(&removed, None), Err(Broken::Sequence { seq: 4 }));
        // Removed, and the rest numbered again: the hashes do not follow.
        for (place, entry) in removed.iter_mut().enumerate() {
            entry.seq = place as u64 + 1;
        }
        assert_eq!(verify(&removed, None), Err(Broken::Chain { seq: 3 }));

        // The first entry of a log follows nothing.
        let mut headless = entries.clone();
        headless[0].previous_hash = entries[3].hash.clone();
        assert_eq!(verify(&headless, None), Err(Broken::Chain { seq: 1 }));
        // An entry's place is part of what is hashed.
        let mut moved = entries;
        moved[4].seq = 6;
        assert_eq!(verify(&moved, None), Err(Broken::Sequence { seq: 6 }));
        moved[4].seq = 5;
        moved[4].record.at_ms += 1;
        assert_eq!(verify(&moved, None), Err(Broken::Hash { seq: 5 }));
    }

    #[test]
    fn two_records_repeat_each_other_when_only_the_time_differs() {
        let first = record(1_000, "conversation.read");
        assert!(first.repeats(&record(2_000, "conversation.read")));
        assert!(!first.repeats(&record(1_000, "message.post")));
        let denied = AuditRecord {
            denied: Some(DenyReason::NoGrant),
            ..first.clone()
        };
        assert!(!first.repeats(&denied));
        let for_zoe = AuditRecord {
            for_whom: vec![PrincipalId::new("prn-zoe").expect("valid")],
            ..first.clone()
        };
        assert!(!first.repeats(&for_zoe));
    }

    #[test]
    fn a_window_begins_on_a_multiple_of_its_length() {
        assert_eq!(window_start(0), 0);
        assert_eq!(window_start(AUDIT_WINDOW_MS - 1), 0);
        assert_eq!(window_start(AUDIT_WINDOW_MS), AUDIT_WINDOW_MS);
        assert_eq!(window_start(-1), -AUDIT_WINDOW_MS);
    }
}
