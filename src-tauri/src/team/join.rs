//! A join this app runs as the joiner (contract D0 5.2-5.5). One link runs one
//! join: the link is spent, and the join kept in the sealed record
//! (`record.rs`), before frame 1 goes out. The workspace is joined only when
//! the host says active with this device's own certificate in a log that
//! replays from the link's root key, and the person said that the inviter
//! heard the same number.

use dure_team::id::{DeviceId, Handle, InviteId, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::{JoinAnswer, JoinerKeys, Member, PublicKey, Random};
use serde::{Deserialize, Serialize};

use super::record::{Host, Progress};

/// A join, as this app keeps it from the moment its link is spent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Joining {
    /// Trusted from the link, and covered by the code.
    pub organization: OrgId,
    /// From the link, for the join's dials: the fingerprint is trusted from it.
    pub host: Host,
    /// Trusted from the link, and covered by the code.
    pub root_key: PublicKey,
    pub invite: InviteId,
    /// The public half of the link's seed. The seed itself is kept nowhere:
    /// the three frames run in one connection, and a join cut short in them
    /// ends.
    pub invite_key: PublicKey,
    /// The link's hints, shown while it waits.
    pub organization_name: String,
    pub inviter_name: String,
    /// When the invite ends, as the link hints; the host's clock decides.
    pub expires_at_ms: u64,
    /// As this person chose it.
    pub display_name: String,
    pub person_key: PublicKey,
    pub device_key: PublicKey,
    pub keystore_class: KeystoreClass,
    /// What this app committed to. It goes to the host only once this app
    /// holds an answer, and is never used twice.
    pub random: Random,
    pub stage: Stage,
    /// The person said that the inviter heard the same number (5.5,
    /// condition 2).
    #[serde(default)]
    pub matched: bool,
    /// How far this device's key came, from its first hello on.
    #[serde(default)]
    pub progress: Progress,
}

/// How far a join came.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Stage {
    /// The link is spent: frame 1 may have gone out, and nothing runs a join
    /// with that link again.
    Spent,
    /// The host named this device and took its request.
    Named { named: Named },
    /// The inviter's answer, checked and kept: the first that held, and never
    /// another.
    Answered { named: Named, answer: JoinAnswer },
    /// It ended without joining.
    Ended { reason: Ended },
}

/// What the host's challenge named, after the checks of 5.2 held.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    pub principal: PrincipalId,
    pub device: DeviceId,
    /// The host's choice.
    pub handle: Handle,
    /// The inviting owner's certificate, as frame 2 led to it from the root
    /// key: whose device's answer this app takes.
    pub inviter: Member,
}

/// Why a join ended.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// The invite does not match its host (5.2): nothing was shown to it.
    NotItsHost,
    /// The host refused the join.
    Refused,
    /// The inviter refused it.
    JoinRefused,
    /// The host did not answer three times in a row before this device's
    /// certificate held.
    Silent,
    /// The person gave it up.
    Cancelled,
    /// The invite ran out.
    Expired,
}

impl Joining {
    /// What this app committed to, which opens the commitment.
    pub fn joiner_keys(&self) -> JoinerKeys {
        JoinerKeys {
            invite_key: self.invite_key,
            person_key: self.person_key,
            device_key: self.device_key,
            random: self.random,
        }
    }

    /// What the host named, once it did.
    pub fn named(&self) -> Option<&Named> {
        match &self.stage {
            Stage::Named { named } | Stage::Answered { named, .. } => Some(named),
            Stage::Spent | Stage::Ended { .. } => None,
        }
    }

    /// The answer this app kept, once it did.
    pub fn answer(&self) -> Option<&JoinAnswer> {
        match &self.stage {
            Stage::Answered { answer, .. } => Some(answer),
            _ => None,
        }
    }
}
