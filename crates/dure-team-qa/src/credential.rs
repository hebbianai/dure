//! What a device proves itself with in a team hello (contract 3.1 to 3.3).

/// The label both ends take the session value from the TLS exporter with.
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-dure-team-hello-v1";

/// What a team credential is signed over, besides the key that signs it: the
/// session it is sent on, the organization the request names and the host
/// the device pinned (contract 3.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFacts {
    /// 32 bytes from the TLS exporter under [`EXPORTER_LABEL`].
    pub exporter: [u8; 32],
    pub organization_id: String,
    pub host_fingerprint: String,
}

/// A device's credential: the hello token it sends on one session.
///
/// A `dk1` or `inv1` token is bound to the session, so a scenario asks for a
/// new one on every connection. The fake host makes credentials it can check
/// itself; a real host's come from a device key and a join.
pub trait Credential: Send + Sync {
    /// The device id the host knows this credential by.
    fn device_id(&self) -> &str;

    /// The token for a hello on the session `facts` describe.
    fn token(&self, facts: &SessionFacts) -> String;
}

/// A token a host must not take, of a given shape. Each is one of the silent
/// cases of contract 3.4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stranger {
    /// `dk1.` and then nothing a reader can split.
    Malformed,
    /// A well-formed `dk1` token for a device no organization has.
    UnknownDevice,
    /// A pairing token, as a phone sends on the phone hub's id.
    PairingToken,
}

impl Stranger {
    pub const ALL: [Self; 3] = [Self::Malformed, Self::UnknownDevice, Self::PairingToken];

    #[must_use]
    pub fn token(self) -> String {
        match self {
            Self::Malformed => "dk1.".to_string(),
            Self::UnknownDevice => format!("dk1.mdev-nobody.{}", "0".repeat(128)),
            Self::PairingToken => "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8".to_string(),
        }
    }
}

/// A credential that signs for one device but names another: a member who
/// tries to pass for someone else, or a signature that does not verify.
pub struct Impersonating<'a> {
    pub signer: &'a dyn Credential,
    pub claims: &'a str,
}

impl Credential for Impersonating<'_> {
    fn device_id(&self) -> &str {
        self.claims
    }

    fn token(&self, facts: &SessionFacts) -> String {
        let signed = self.signer.token(facts);
        let signature = &signed[signed.len().saturating_sub(128)..];
        format!("dk1.{}.{signature}", self.claims)
    }
}
