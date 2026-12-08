//! The two hashes of a join: what the joiner commits to before the host
//! answers, and the six digits both people compare.

use std::fmt;

use super::credential::HostFingerprint;
use super::hex::hex_bytes;
use super::input::Purpose;
use super::{PublicKey, SigningInput};
use crate::id::{InviteId, OrgId};

hex_bytes!(
    /// A value one side of a join chose at random.
    Random,
    32
);
hex_bytes!(
    /// What a joiner fixes before it sees the host's random value.
    Commitment,
    32
);

/// What a joiner commits to first and shows afterwards.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinerKeys {
    pub invite: InviteId,
    pub person_key: PublicKey,
    pub device_key: PublicKey,
    pub random: Random,
}

impl JoinerKeys {
    pub fn commitment(&self) -> Commitment {
        let input = SigningInput::new(Purpose::JoinCommitment)
            .text(self.invite.as_str())
            .bytes(self.person_key.as_bytes())
            .bytes(self.device_key.as_bytes())
            .bytes(self.random.as_bytes());
        Commitment::new(input.digest())
    }
}

/// The six digits. Each side computes them from what it pinned or was told
/// by the other person, and neither sends them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JoinCode(u32);

impl JoinCode {
    const CODES: u64 = 1_000_000;

    /// `host` and `owner_key` are the caller's own: the joiner's come from
    /// its link, the owner's are the ones her app pinned.
    pub fn of(
        host: &HostFingerprint,
        organization: &OrgId,
        owner_key: &PublicKey,
        joiner: &JoinerKeys,
        host_random: &Random,
    ) -> Self {
        let digest = SigningInput::new(Purpose::JoinCode)
            .bytes(host.as_bytes())
            .text(organization.as_str())
            .bytes(owner_key.as_bytes())
            .text(joiner.invite.as_str())
            .bytes(joiner.person_key.as_bytes())
            .bytes(joiner.device_key.as_bytes())
            .bytes(joiner.random.as_bytes())
            .bytes(host_random.as_bytes())
            .digest();
        let [a, b, c, d, e, f, g, h, ..] = digest;
        let code = u64::from_be_bytes([a, b, c, d, e, f, g, h]) % Self::CODES;
        Self(code as u32)
    }
}

impl fmt::Display for JoinCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:06}", self.0)
    }
}
