//! The one-time pairing codes this hub has drawn, and redeeming one (#1407).
//!
//! `dure_hub_protocol::redemption` is the contract with the phone. This is the
//! hub's side of it: a code holds a secret that registers one phone, for a few
//! minutes, and until then nothing is registered.
//!
//! # In memory only
//!
//! The codes live in the memory of the process that hosts the hub. An app that
//! quits, or a backend that is replaced, forgets the ones nobody redeemed, and
//! the person draws a new one. Nothing a code is worth is ever on disk.
//!
//! A phone that redeemed a code may still repeat it after that: the device
//! list keeps a digest of its secret and redemption name
//! ([`DeviceToken::redemption`]), and the repeat is answered from there.
//!
//! # The device id comes first
//!
//! A code reserves the id its phone will get. The desktop records the SSH
//! invite in the same QR under that id, so removing one device later reaches
//! both.
//!
//! # One lock
//!
//! Finding the secret, registering the phone and remembering who redeemed the
//! code happen under one lock. So two connections with one name register one
//! device, two names never both win, and a code withdrawn meanwhile is either
//! never redeemed or leaves a device that [`PairingCodes::revoke`] then
//! removes. [`PairingCodes::withdraw`] takes a code back only while nobody has
//! redeemed it, so a screen that draws a new one never removes a phone.

use super::devices::DeviceRegistry;
use super::identity::{DeviceToken, Drawn, IdentityError, Redeemed, random_token};
use super::listener::{self, TlsConnection};
use dure_hub_protocol::redemption::{self, KnownAs, RedemptionId};
use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq as _;

/// How long a code can be redeemed. The SSH invite in the same QR is given as
/// long, from when it starts.
pub const CODE_LIFETIME: Duration = Duration::from_secs(300);

/// How long the phone that redeemed a code may repeat it, counted from the
/// redemption: an answer can be lost in the last second of the code.
const REPEAT_WINDOW: Duration = Duration::from_secs(300);

/// How many codes are kept. A screen shows one at a time, so the oldest goes.
const MOST_CODES: usize = 16;

/// The longest name a phone may give itself, in characters.
const LONGEST_LABEL: usize = 64;

/// A code as it goes into a QR.
pub struct DrawnCode {
    /// The id of the device its redemption registers.
    pub device_id: String,
    /// Never log it.
    pub secret: String,
}

/// The codes drawn by one hub. The screen draws them and the connections
/// redeem them, so the host shares one value with everything that serves.
#[derive(Default)]
pub struct PairingCodes {
    drawn: Mutex<Vec<Code>>,
}

struct Code {
    secret: String,
    device_id: String,
    /// What the device is called when the phone sends no usable name.
    label: String,
    /// The computer that drew it, where that said so ([`PairingCodes::draw_for`]).
    drawn: Option<Drawn>,
    /// `None` until a phone redeems it.
    redeemed_by: Option<RedemptionId>,
    /// When the code is forgotten. A repeat after that is answered from the
    /// device list.
    until: Moment,
}

/// What became of a code a screen took back ([`PairingCodes::withdraw`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Withdrawal {
    /// Nobody had redeemed it, and nobody can now.
    Withdrawn,
    /// A phone redeemed it: it is on the device list, and stays there.
    Redeemed,
    /// This hub does not know it: it ran out, or the hub started again.
    Gone,
}

/// Whom a removal names.
#[derive(Clone, Copy)]
pub enum Whom<'a> {
    /// One device, by its id.
    One(&'a str),
    /// Every device, and every code that may still bring one.
    Everyone,
}

impl Whom<'_> {
    fn names(self, device_id: &str) -> bool {
        match self {
            Self::One(one) => one == device_id,
            Self::Everyone => true,
        }
    }
}

/// What a removal took ([`PairingCodes::revoke`]).
pub struct Revoked {
    pub phones: Vec<DeviceToken>,
    /// A code was taken back.
    pub code: bool,
}

impl Revoked {
    /// Whether there was anything to remove.
    #[must_use]
    pub fn any(&self) -> bool {
        self.code || !self.phones.is_empty()
    }
}

/// Why a redemption got no device.
#[derive(Debug)]
enum Unredeemed {
    /// The secret opens nothing, or not for this phone. The person needs a new
    /// code. One answer for every reason: a stranger learns nothing from it.
    Refused,
    /// This hub could not do it. The code is as good as before.
    Failed(IdentityError),
}

impl From<IdentityError> for Unredeemed {
    fn from(error: IdentityError) -> Self {
        Self::Failed(error)
    }
}

impl PairingCodes {
    /// Draw a code. `label` is what the device is called when the phone that
    /// redeems it sends no usable name.
    ///
    /// # Errors
    /// When this machine gives no random bytes.
    pub fn draw(&self, label: String) -> Result<DrawnCode, IdentityError> {
        self.draw_at(label, None, Moment::now())
    }

    /// [`Self::draw`] for another computer, on a full Host's own hub. A phone
    /// that says it is somebody at any other computer gets nothing by it.
    ///
    /// # Errors
    /// As [`Self::draw`].
    pub fn draw_for(&self, label: String, drawn: Drawn) -> Result<DrawnCode, IdentityError> {
        self.draw_at(label, Some(drawn), Moment::now())
    }

    fn draw_at(
        &self,
        label: String,
        by: Option<Drawn>,
        now: Moment,
    ) -> Result<DrawnCode, IdentityError> {
        let code = DrawnCode {
            device_id: super::devices::new_device_id()?,
            secret: random_token()?,
        };
        let mut drawn = self.current(now);
        if drawn.len() >= MOST_CODES {
            drawn.remove(0);
        }
        drawn.push(Code {
            secret: code.secret.clone(),
            device_id: code.device_id.clone(),
            label,
            drawn: by,
            redeemed_by: None,
            until: now.after(CODE_LIFETIME),
        });
        Ok(code)
    }

    /// Take back the code drawn for `device_id`, unless a phone has redeemed
    /// it.
    ///
    /// # Errors
    /// When the device list cannot be read, for a code this hub has
    /// forgotten.
    pub fn withdraw(
        &self,
        registry: &DeviceRegistry,
        device_id: &str,
    ) -> Result<Withdrawal, IdentityError> {
        // Held while the list is read: a code is registered under this lock,
        // so it cannot be redeemed between the two looks.
        let mut drawn = self.current(Moment::now());
        if let Some(index) = drawn.iter().position(|code| code.device_id == device_id) {
            if drawn[index].redeemed_by.is_some() {
                return Ok(Withdrawal::Redeemed);
            }
            drawn.remove(index);
            return Ok(Withdrawal::Withdrawn);
        }
        let listed = registry
            .load()?
            .iter()
            .any(|device| device.device_id == device_id);
        Ok(if listed {
            Withdrawal::Redeemed
        } else {
            Withdrawal::Gone
        })
    }

    /// Remove from `registry` the devices `whom` names, and the codes that were
    /// drawn for them.
    ///
    /// # Errors
    /// When the device list cannot be read or written. The codes are gone then
    /// too.
    pub fn revoke(
        &self,
        registry: &DeviceRegistry,
        whom: Whom<'_>,
    ) -> Result<Revoked, IdentityError> {
        // The codes first: a phone that redeems one before this line has a
        // device on the list for the next one, and none can after it.
        let code = {
            let mut drawn = self.current(Moment::now());
            let before = drawn.len();
            drawn.retain(|code| !whom.names(&code.device_id));
            drawn.len() != before
        };
        let phones = match whom {
            Whom::One(device_id) => registry.revoke(device_id)?.into_iter().collect(),
            Whom::Everyone => registry.revoke_all()?,
        };
        Ok(Revoked { phones, code })
    }

    /// The device of the phone that redeems `secret` as `name`, which said
    /// it is `known_as` at the computer that drew the code.
    fn redeem(
        &self,
        registry: &DeviceRegistry,
        secret: &str,
        name: &RedemptionId,
        phone: &Phone<'_>,
        now: Moment,
    ) -> Result<DeviceToken, Unredeemed> {
        // Without a name every phone would be the one that redeemed the code.
        if name.as_bytes().is_empty() {
            return Err(Unredeemed::Refused);
        }
        let repeat = redemption_digest(secret, name);
        let mut drawn = self.current(now);
        // Compared in constant time and to the end, as a device token is
        // (`identity::authenticate`).
        let mut found = None;
        for (index, code) in drawn.iter().enumerate() {
            if code.secret.as_bytes().ct_eq(secret.as_bytes()).into() {
                found = Some(index);
            }
        }
        match found.and_then(|index| drawn.get_mut(index)) {
            Some(code) if code.redeemed_by.is_none() => {
                let known_as = phone.known_as.filter(|named| named.is_well_formed());
                if let (Some(drawn), Some(known_as)) = (&code.drawn, known_as)
                    && drawn.by != known_as.computer
                {
                    return Err(Unredeemed::Refused);
                }
                let label = phone_label(phone.label).unwrap_or_else(|| code.label.clone());
                let device = registry.register_redeemed(
                    code.device_id.clone(),
                    label,
                    now.unix_ms(),
                    repeat,
                    known_as.cloned(),
                    code.drawn.clone(),
                )?;
                code.redeemed_by = Some(name.clone());
                Ok(device)
            }
            // Redeemed already, here or before this hub started: the same
            // phone again, from the list. Another name has another digest, and
            // a device removed meanwhile is not handed out again.
            _ => {
                let devices = registry.load()?;
                let mut repeated = None;
                for device in devices {
                    let matches = device
                        .redemption
                        .as_ref()
                        .is_some_and(|digest| digest.as_bytes().ct_eq(repeat.as_bytes()).into());
                    if matches
                        && device
                            .redeemed
                            .is_some_and(|redeemed| repeats(redeemed, now))
                    {
                        repeated = Some(device);
                    }
                }
                repeated.ok_or(Unredeemed::Refused)
            }
        }
    }

    /// Whether a code drawn here still counts: a phone may still redeem it,
    /// so the hub stays where phones reach it.
    #[must_use]
    pub fn any_open(&self) -> bool {
        !self.current(Moment::now()).is_empty()
    }

    /// The codes that still count at `now`. The others are forgotten.
    fn current(&self, now: Moment) -> MutexGuard<'_, Vec<Code>> {
        let mut drawn = self.drawn.lock().unwrap_or_else(|error| error.into_inner());
        drawn.retain(|code| !now.reached(code.until));
        drawn
    }
}

/// Whether a redemption at `redeemed.at_ms` may still be repeated at `now`.
/// Only the wall clock is kept across a restart.
fn repeats(redeemed: Redeemed, now: Moment) -> bool {
    let window = u64::try_from(REPEAT_WINDOW.as_millis()).unwrap_or(u64::MAX);
    let now_ms = now.unix_ms();
    now_ms >= redeemed.at_ms && now_ms - redeemed.at_ms < window
}

/// What the device list keeps of one redemption: enough to know the same phone
/// again, and nothing that opens anything.
fn redemption_digest(secret: &str, name: &RedemptionId) -> String {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    digest.update(b"dure-hub redemption v1\0");
    digest.update(
        &u64::try_from(secret.len())
            .unwrap_or(u64::MAX)
            .to_be_bytes(),
    );
    digest.update(secret.as_bytes());
    digest.update(name.as_bytes());
    digest
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What a phone that redeems a code says of itself: the name it gives
/// itself, and who it is at the computer that drew the code. A stranger's
/// words until the redemption registers it: a name of another shape is not
/// kept.
pub(super) struct Phone<'a> {
    pub(super) label: &'a str,
    pub(super) known_as: Option<&'a KnownAs>,
}

#[cfg(test)]
impl<'a> Phone<'a> {
    /// A phone that says only what it calls itself.
    fn named(label: &'a str) -> Self {
        Self {
            label,
            known_as: None,
        }
    }
}

/// Answer a phone that greeted with a code's secret.
///
/// How the connection ends is the answer when there is no document:
/// - A refusal ends with `close_notify`, and the phone asks for a new code. A
///   hub that draws no codes refuses every secret.
/// - Everything else that goes wrong ends without it, and the phone tries the
///   same code again. So a phone that was registered and not told never hears
///   a refusal.
pub(super) fn serve(
    mut tls: TlsConnection,
    registry: &DeviceRegistry,
    codes: Option<&PairingCodes>,
    secret: &str,
    name: &RedemptionId,
    phone: &Phone<'_>,
) {
    let redeemed = codes
        .ok_or(Unredeemed::Refused)
        .and_then(|codes| codes.redeem(registry, secret, name, phone, Moment::now()));
    let device = match redeemed {
        Ok(device) => device,
        Err(Unredeemed::Refused) => {
            tls.conn.send_close_notify();
            // A phone that already left needs no answer.
            let _ = tls.flush();
            return;
        }
        Err(Unredeemed::Failed(error)) => {
            eprintln!("[hub] Could not register the phone that redeemed a pairing code: {error}");
            return;
        }
    };
    if listener::write_ack(&mut tls, &device).is_err() {
        return;
    }
    if let Ok(document) = redemption::encode(&device.token) {
        let _ = tls.write_all(&document).and_then(|()| tls.flush());
    }
}

/// The name a phone gave itself, as this computer lists it. The hub does not
/// know the phone yet, so it is a stranger's text: one line, of a length that
/// fits a list, without characters that are not shown or that reorder what is
/// around them. `None` when nothing is left.
fn phone_label(text: &str) -> Option<String> {
    let shown: String = text
        .chars()
        .map(|character| {
            if character.is_whitespace() || character.is_control() {
                ' '
            } else {
                character
            }
        })
        .filter(|character| !is_unseen(*character))
        .collect();
    let line = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = line.chars().take(LONGEST_LABEL).collect();
    let label = cut.trim_end();
    (!label.is_empty()).then(|| label.to_string())
}

/// Marks of no width, and the ones that set the direction of the text after
/// them.
fn is_unseen(character: char) -> bool {
    matches!(
        u32::from(character),
        0x00AD
            | 0x034F
            | 0x061C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFEFF
            | 0xFFA0
            | 0xFFF0..=0xFFFB
            | 0xE0000..=0xE0FFF
    )
}

/// One moment on both of this machine's clocks.
///
/// The monotonic clock stands still while a Mac sleeps, so on it alone a code
/// drawn before the lid closed would still be good the next morning. The wall
/// clock can be set back. What ends on either clock has ended.
#[derive(Clone, Copy, Debug)]
struct Moment {
    monotonic: Instant,
    wall: SystemTime,
}

impl Moment {
    fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn after(self, span: Duration) -> Self {
        Self {
            monotonic: self.monotonic + span,
            wall: self.wall + span,
        }
    }

    fn reached(self, end: Self) -> bool {
        self.monotonic >= end.monotonic || self.wall >= end.wall
    }

    fn unix_ms(self) -> u64 {
        self.wall
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|since| u64::try_from(since.as_millis()).ok())
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "pairing_codes_tests.rs"]
mod tests;
