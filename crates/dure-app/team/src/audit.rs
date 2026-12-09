//! The audit log: who did what to which resource, and whether it was
//! allowed, as a chain of hashes.
//!
//! Every entry carries the hash of the one before it, so an entry that was
//! changed, removed or put between two others breaks the chain from there
//! on. [`verify`] finds where. `testdata/audit-v1.json` is the contract of
//! what is hashed.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::admission;
use crate::id::{Action, DeviceId, HomeId, LimitKind, PrincipalId};
use crate::policy::DenyReason;
use crate::resource::{ResourceRef, Scope};

/// How long one reader, writer or refusal is recorded once: five minutes.
/// The same thing done again within the same window writes no second
/// entry.
pub const AUDIT_WINDOW_MS: i64 = 5 * 60 * 1_000;

/// The most denials recorded one by one for one caller in one window: what
/// a person was denied, and what every agent their backend spoke for was
/// denied, together. One more entry then says that more were denied
/// ([`Denial::more_not_recorded`]). Each one names what was asked for, so whoever is denied
/// chooses what is written: without a bound, asking for one thing after
/// another that does not exist would fill the log, and with a bound for
/// each agent, so would registering more agents. What is denied past the
/// bound is denied all the same, and not recorded until the next window.
pub const MAX_DENIALS_RECORDED: usize = 20;
/// The longest name of a reason.
const MAX_DENIAL_BYTES: usize = 64;
/// What the last denial recorded for a caller in a window says in place of
/// its reason: more were denied them after it, and are not recorded.
const MORE_NOT_RECORDED: &str = "more_not_recorded";

/// What the reason begins with when a caller reached a limit.
const LIMITED: &str = "limited_";

/// What the first entry of a log names as the hash before it.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The first line of what is hashed. A change to what is hashed changes it.
pub const FORM: &str = "dure.team.audit/v1";

/// The form of a record about someone ([`AuditRecord::about`]): what the first
/// form hashes, and one line more for whom. A record about nobody is written in
/// the first form, which every build checks.
pub const FORM_ABOUT: &str = "dure.team.audit/v2";

/// The form `record` is written in.
fn form_of(record: &AuditRecord) -> &'static str {
    if record.about.is_some() {
        FORM_ABOUT
    } else {
        FORM
    }
}

fn first_form() -> String {
    FORM.to_string()
}

fn is_first_form(form: &str) -> bool {
    form == FORM
}

/// Why a request was denied, by the name it was written with: a
/// [`DenyReason`] as a document names it.
///
/// It is kept as the name, not as the reason this build reads it as. An
/// entry a newer host wrote with a reason this build does not know still
/// hashes to what it says, and its chain still verifies.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Denial(String);

impl Denial {
    pub fn of(reason: DenyReason) -> Self {
        let name = serde_json::to_value(reason)
            .ok()
            .and_then(|name| name.as_str().map(str::to_string));
        Self(name.unwrap_or_else(|| "unknown".to_string()))
    }

    /// The caller spoke for an agent from a backend the agent does not run on.
    pub(crate) fn wrong_home() -> Self {
        Self("wrong_home".to_string())
    }

    /// The caller named, as what an agent's turn started with, a delivery
    /// that went to none of their agents.
    pub(crate) fn unknown_delivery() -> Self {
        Self("unknown_delivery".to_string())
    }

    /// The caller reached this limit, and was told to come back.
    pub(crate) fn limited(limit: &LimitKind) -> Self {
        Self(format!("{LIMITED}{}", limit.as_str().replace('.', "_")))
    }

    pub(crate) fn is_limited(&self) -> bool {
        self.0.starts_with(LIMITED)
    }

    /// What the entry that reaches the bound says: this was denied, and
    /// so was more after it that is not recorded. So a caller who uses up
    /// the bound to act unseen is seen doing that.
    pub fn more_not_recorded() -> Self {
        Self(MORE_NOT_RECORDED.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The reason as this build knows it: one it does not know reads as
    /// [`DenyReason::Unknown`].
    pub fn reason(&self) -> DenyReason {
        serde_json::from_value(self.0.as_str().into()).unwrap_or(DenyReason::Unknown)
    }
}

impl TryFrom<String> for Denial {
    type Error = &'static str;

    /// A reason's name is a short run of lowercase letters, digits and
    /// `_`: nothing that could be read as another line of what is hashed.
    fn try_from(name: String) -> Result<Self, Self::Error> {
        let named = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
        if name.is_empty() || name.len() > MAX_DENIAL_BYTES || !name.bytes().all(named) {
            return Err("not a reason's name");
        }
        Ok(Self(name))
    }
}

impl From<Denial> for String {
    fn from(denial: Denial) -> Self {
        denial.0
    }
}

/// One thing that was asked of a host, and how it was decided.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecord {
    pub at_ms: i64,
    /// Who it was asked as: a person, or the agent a backend spoke for.
    pub principal: PrincipalId,
    /// Whose device or backend asked, as the transport proved: the person
    /// themselves, or for an agent, the person whose backend spoke for it.
    pub caller: PrincipalId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceId>,
    /// The backend it came through, when the transport proved one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<HomeId>,
    /// The people an agent was working for, besides its owner, as its
    /// backend said by the delivery it named. That is the backend's word:
    /// it narrows what the agent may do, and proves nothing about what
    /// those people asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub for_whom: Vec<PrincipalId>,
    pub action: Action,
    pub resource: ResourceRef,
    /// Why it was denied. Absent for what was allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denied: Option<Denial>,
    /// Whom it was about, when that is someone besides who asked and the
    /// resource does not name them: whom a member put in a conversation, whose
    /// join was answered, confirmed or refused, who was taken out, whose
    /// message was taken down, whom a limit holds, which agent was seated.
    /// Only owners read the audit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<PrincipalId>,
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
    /// The form its hash was made in. Left out for the first form, which
    /// is [`FORM`]. A later form names itself, so a build that does not
    /// know it says so instead of calling the entry changed.
    #[serde(default = "first_form", skip_serializing_if = "is_first_form")]
    pub form: String,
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

/// A stretch of time one thing is recorded once in: from when it begins
/// until the next one does.
pub type Window = std::ops::Range<i64>;

/// The window that holds `now_ms`.
pub fn window(now_ms: i64) -> Window {
    let start = admission::window_start(AUDIT_WINDOW_MS, now_ms);
    start..start.saturating_add(AUDIT_WINDOW_MS)
}

/// Puts a record in its place after the entry whose hash is
/// `previous_hash`.
pub fn seal(seq: u64, previous_hash: &str, record: AuditRecord) -> AuditEntry {
    let form = form_of(&record);
    AuditEntry {
        form: form.to_string(),
        seq,
        previous_hash: previous_hash.to_string(),
        hash: hash_of(form, seq, previous_hash, &record),
        record,
    }
}

/// What is hashed: one line for the form, and one for each field in a
/// fixed order. No id, name or hash holds a line break, a comma or a
/// slash, so no two records read the same.
fn hash_of(form: &str, seq: u64, previous_hash: &str, record: &AuditRecord) -> String {
    let absent = "-";
    let scope = match &record.resource.scope {
        Scope::Organization(id) => format!("organization:{id}"),
        Scope::Home(id) => format!("home:{id}"),
    };
    let for_whom: Vec<&str> = record.for_whom.iter().map(PrincipalId::as_str).collect();
    let denied = record.denied.as_ref().map(Denial::as_str);
    let mut lines = vec![
        form.to_string(),
        seq.to_string(),
        previous_hash.to_string(),
        record.at_ms.to_string(),
        record.principal.to_string(),
        record.caller.to_string(),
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
        denied.unwrap_or(absent).to_string(),
    ];
    if form == FORM_ABOUT {
        lines.push(
            record
                .about
                .as_ref()
                .map_or(absent, PrincipalId::as_str)
                .to_string(),
        );
    }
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
    /// The entry is in a form this build does not know. It cannot be
    /// checked here, which is not to say it was changed: a newer build
    /// checks it.
    Form { seq: u64 },
}

/// Checks that `entries` are one unbroken run of the chain, each as it was
/// written. `after` is the entry just before them; without it they begin
/// the log.
pub fn verify(entries: &[AuditEntry], after: Option<&AuditEntry>) -> Result<(), Broken> {
    let mut seq = after.map_or(0, |entry| entry.seq);
    let mut previous = after.map_or(GENESIS, |entry| entry.hash.as_str());
    for entry in entries {
        if seq.checked_add(1) != Some(entry.seq) {
            return Err(Broken::Sequence { seq: entry.seq });
        }
        if entry.previous_hash != previous {
            return Err(Broken::Chain { seq: entry.seq });
        }
        if ![FORM, FORM_ABOUT].contains(&entry.form.as_str()) {
            return Err(Broken::Form { seq: entry.seq });
        }
        // A record is written in the form of what it says: one that names
        // whom it is about in the first form, or nobody in the second, was
        // changed.
        let hash = hash_of(&entry.form, entry.seq, &entry.previous_hash, &entry.record);
        if entry.form != form_of(&entry.record) || entry.hash != hash {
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
            caller: PrincipalId::new("prn-theo").expect("valid"),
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
            about: None,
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
    fn an_entry_in_a_form_this_build_does_not_know_is_said_to_be_that() {
        let mut entries = chain(3);
        assert_eq!(verify(&entries, None), Ok(()));
        // A later form names itself. It is not checked here, and it is not
        // called changed either.
        entries[1].form = "dure.team.audit/v3".to_string();
        assert_eq!(verify(&entries, None), Err(Broken::Form { seq: 2 }));
        // The first form is left out of a document, and read back as it.
        let document = serde_json::to_value(&chain(1)[0]).expect("encodes");
        assert_eq!(document.get("form"), None);
        let read: AuditEntry = serde_json::from_value(document).expect("decodes");
        assert_eq!(read.form, FORM);
    }

    #[test]
    fn no_entry_follows_the_last_place_there_is() {
        let last = seal(u64::MAX, GENESIS, record(1_000, "conversation.read"));
        let after = seal(0, &last.hash, record(2_000, "conversation.read"));
        assert_eq!(
            verify(std::slice::from_ref(&after), Some(&last)),
            Err(Broken::Sequence { seq: 0 })
        );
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
            denied: Some(Denial::of(DenyReason::NoGrant)),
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
        let first = 0..AUDIT_WINDOW_MS;
        assert_eq!(window(0), first);
        assert_eq!(window(AUDIT_WINDOW_MS - 1), first);
        assert_eq!(window(AUDIT_WINDOW_MS), first.end..2 * AUDIT_WINDOW_MS);
        assert_eq!(window(-1), -AUDIT_WINDOW_MS..0);
    }
}
