//! The one-time pairing codes this hub has drawn, and redeeming one (#1407).
//!
//! `dure_hub_protocol::redemption` is the contract with the phone. This is the
//! hub's side of it: a code holds a secret that registers one phone, for a few
//! minutes, and until then nothing is registered.
//!
//! # In memory only
//!
//! A hub that restarts has drawn no codes and refuses the ones from before, so
//! the person draws a new one. Nothing a code is worth is ever on disk.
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
//! removes.

use super::devices::DeviceRegistry;
use super::identity::{DeviceToken, IdentityError, random_token};
use super::listener::{self, TlsConnection};
use dure_hub_protocol::redemption::{self, RedemptionId};
use std::io::Write as _;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq as _;

/// How long a code can be redeemed. The SSH invite in the same QR lasts as
/// long.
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
    /// `None` until a phone redeems it.
    redeemed_by: Option<RedemptionId>,
    /// When the code is forgotten. Redeeming it moves this to the end of the
    /// time to repeat.
    until: Moment,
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
        self.draw_at(label, Moment::now())
    }

    fn draw_at(&self, label: String, now: Moment) -> Result<DrawnCode, IdentityError> {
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
            redeemed_by: None,
            until: now.after(CODE_LIFETIME),
        });
        Ok(code)
    }

    /// Remove a device from `registry`, and the code that was drawn for it.
    /// `false` when there was neither.
    ///
    /// # Errors
    /// When the device list cannot be read or written. The code is gone then
    /// too.
    pub fn revoke(
        &self,
        registry: &DeviceRegistry,
        device_id: &str,
    ) -> Result<bool, IdentityError> {
        // The code first: a phone that redeems it before this line has a
        // device on the list for the next one, and none can after it.
        let withdrawn = {
            let mut drawn = self.current(Moment::now());
            let before = drawn.len();
            drawn.retain(|code| code.device_id != device_id);
            drawn.len() != before
        };
        Ok(registry.revoke(device_id)? || withdrawn)
    }

    /// The device of the phone that redeems `secret` as `name`.
    fn redeem(
        &self,
        registry: &DeviceRegistry,
        secret: &str,
        name: &RedemptionId,
        label: &str,
        now: Moment,
    ) -> Result<DeviceToken, Unredeemed> {
        // Without a name every phone would be the one that redeemed the code.
        if name.as_bytes().is_empty() {
            return Err(Unredeemed::Refused);
        }
        let mut drawn = self.current(now);
        // Compared in constant time and to the end, as a device token is
        // (`identity::authenticate`).
        let mut found = None;
        for (index, code) in drawn.iter().enumerate() {
            if code.secret.as_bytes().ct_eq(secret.as_bytes()).into() {
                found = Some(index);
            }
        }
        let code = found
            .and_then(|index| drawn.get_mut(index))
            .ok_or(Unredeemed::Refused)?;
        match &code.redeemed_by {
            Some(redeemed_by) => {
                if !bool::from(redeemed_by.as_bytes().ct_eq(name.as_bytes())) {
                    return Err(Unredeemed::Refused);
                }
                // From the list: a device removed meanwhile is not handed out
                // again.
                registry
                    .load()?
                    .into_iter()
                    .find(|device| device.device_id == code.device_id)
                    .ok_or(Unredeemed::Refused)
            }
            None => {
                let label = phone_label(label).unwrap_or_else(|| code.label.clone());
                let device =
                    registry.register_redeemed(code.device_id.clone(), label, now.unix_ms())?;
                code.redeemed_by = Some(name.clone());
                code.until = now.after(REPEAT_WINDOW);
                Ok(device)
            }
        }
    }

    /// The codes that still count at `now`. The others are forgotten.
    fn current(&self, now: Moment) -> MutexGuard<'_, Vec<Code>> {
        let mut drawn = self.drawn.lock().unwrap_or_else(|error| error.into_inner());
        drawn.retain(|code| !now.reached(code.until));
        drawn
    }
}

/// Answer a phone that greeted with a code's secret. `registered` is told the
/// device before the phone is.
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
    label: &str,
    registered: impl FnOnce(&DeviceToken),
) {
    let redeemed = codes
        .ok_or(Unredeemed::Refused)
        .and_then(|codes| codes.redeem(registry, secret, name, label, Moment::now()));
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
    registered(&device);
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
