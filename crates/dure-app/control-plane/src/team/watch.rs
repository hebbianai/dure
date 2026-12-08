//! What a member's watch of an organization needs beside the core's rules
//! (#1405 point 11, D0 9.2): a wake for when the organization stores
//! something, the call that ends a removed device's connections, and a
//! cursor only this host can make.

use std::fmt::Write as _;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use dure_team::frame::Cursor;
use dure_team::id::{DeviceId, OrgId};
use ring::hmac;
use ring::rand::SystemRandom;

/// Ends every connection a device has open, for an organization: given by
/// the hub's team link while it runs.
pub(crate) type Closer = Arc<dyn Fn(&OrgId, &DeviceId) + Send + Sync>;

/// What wakes one organization's watchers: how many times it stored
/// something, and a signal each time that rises.
#[derive(Debug, Default)]
pub(crate) struct Wake {
    stored: Mutex<u64>,
    rose: Condvar,
}

impl Wake {
    /// How many times the organization stored something so far.
    pub(crate) fn count(&self) -> u64 {
        *self.stored.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The organization stored something: whoever waits looks again.
    pub(crate) fn rise(&self) {
        let mut stored = self.stored.lock().unwrap_or_else(PoisonError::into_inner);
        *stored = stored.wrapping_add(1);
        self.rose.notify_all();
    }

    /// Waits until the count is no longer `seen`, or `wait` has passed.
    pub(crate) fn wait_past(&self, seen: u64, wait: Duration) {
        let stored = self.stored.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = self
            .rose
            .wait_timeout_while(stored, wait, |count| *count == seen);
        drop(waited.unwrap_or_else(PoisonError::into_inner));
    }
}

/// How long a cursor is taken after the host gave it (D0 9.2).
pub(crate) const CURSOR_LASTS_MS: i64 = 10 * 60 * 1_000;

/// How far ahead of this host's clock a cursor may say it was given: a
/// little, for a clock set back a moment since.
const CURSOR_AHEAD_MS: i64 = 60 * 1_000;

/// The version of a cursor's layout: the first byte of every one.
const CURSOR_VERSION: u8 = 1;

/// What the seal signs over, before the cursor's fields.
const CURSOR_PURPOSE: &[u8] = b"dure team watch cursor\0";

/// Bytes of a cursor: its version, the log position, when it was given and
/// the seal.
const CURSOR_BYTES: usize = 1 + 8 + 8 + 32;

/// What seals this host's cursors: a key of its own, made when hosting
/// begins and kept nowhere. A cursor from before a restart is no longer
/// one, so its watcher starts again with a gap, as one ten minutes old does.
pub(crate) struct CursorKey(hmac::Key);

impl CursorKey {
    pub(crate) fn new() -> Self {
        let key = hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new());
        Self(key.expect("the system gives random bytes"))
    }

    /// The cursor to go on from `seq`, for `device` in `organization`, as
    /// given at `now_ms`.
    pub(crate) fn seal(
        &self,
        organization: &OrgId,
        device: &DeviceId,
        seq: u64,
        now_ms: i64,
    ) -> Cursor {
        let mut bytes = Vec::with_capacity(CURSOR_BYTES);
        bytes.push(CURSOR_VERSION);
        bytes.extend_from_slice(&seq.to_be_bytes());
        bytes.extend_from_slice(&now_ms.to_be_bytes());
        let tag = self.tag(organization, device, &bytes);
        bytes.extend_from_slice(tag.as_ref());
        let mut text = String::with_capacity(CURSOR_BYTES * 2);
        for byte in bytes {
            write!(text, "{byte:02x}").expect("a string takes every byte");
        }
        Cursor::new(text).expect("a sealed cursor is within the bound")
    }

    /// Where `cursor` goes on from, if this host gave it to this very device
    /// of this organization, and less than [`CURSOR_LASTS_MS`] ago. Anything
    /// else is no cursor of the watcher's: forged, another's, or too old.
    pub(crate) fn open(
        &self,
        cursor: &Cursor,
        organization: &OrgId,
        device: &DeviceId,
        now_ms: i64,
    ) -> Option<u64> {
        let text = String::from(cursor.clone());
        let bytes = decode(&text)?;
        let (fields, seal) = bytes.split_at_checked(1 + 8 + 8)?;
        if fields[0] != CURSOR_VERSION || seal.len() != 32 {
            return None;
        }
        let input = signed(organization, device, fields);
        hmac::verify(&self.0, &input, seal).ok()?;
        let seq = u64::from_be_bytes(fields[1..9].try_into().ok()?);
        let given_ms = i64::from_be_bytes(fields[9..17].try_into().ok()?);
        let age = now_ms.checked_sub(given_ms)?;
        (-CURSOR_AHEAD_MS..CURSOR_LASTS_MS)
            .contains(&age)
            .then_some(seq)
    }

    fn tag(&self, organization: &OrgId, device: &DeviceId, fields: &[u8]) -> hmac::Tag {
        hmac::sign(&self.0, &signed(organization, device, fields))
    }
}

/// What a cursor's seal signs: whose it is, and its fields.
fn signed(organization: &OrgId, device: &DeviceId, fields: &[u8]) -> Vec<u8> {
    let mut input = Vec::with_capacity(CURSOR_PURPOSE.len() + 96 + fields.len());
    input.extend_from_slice(CURSOR_PURPOSE);
    input.extend_from_slice(organization.as_str().as_bytes());
    input.push(0);
    input.extend_from_slice(device.as_str().as_bytes());
    input.push(0);
    input.extend_from_slice(fields);
    input
}

/// The bytes of exactly [`CURSOR_BYTES`] written as lowercase hexadecimal.
fn decode(text: &str) -> Option<Vec<u8>> {
    if text.len() != CURSOR_BYTES * 2 {
        return None;
    }
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harbor() -> OrgId {
        OrgId::new(format!("org-{}", "5a".repeat(16))).unwrap()
    }

    fn device(name: &str) -> DeviceId {
        DeviceId::new(name).unwrap()
    }

    const NOW: i64 = 1_700_000_000_000;

    /// A cursor opens for the device and organization it was given to, and
    /// for nothing else: not another device's, another organization's,
    /// another host's, one changed by a byte, nor one too old.
    #[test]
    fn a_cursor_opens_only_where_and_while_it_was_given() {
        let key = CursorKey::new();
        let (mina, theo) = (device("mdev-mina"), device("mdev-theo"));
        let cursor = key.seal(&harbor(), &mina, 42, NOW);
        assert_eq!(key.open(&cursor, &harbor(), &mina, NOW), Some(42));
        let later = NOW + CURSOR_LASTS_MS - 1;
        assert_eq!(key.open(&cursor, &harbor(), &mina, later), Some(42));

        let cove = OrgId::new(format!("org-{}", "c0".repeat(16))).unwrap();
        let other_host = CursorKey::new();
        let text = String::from(cursor.clone());
        let changed = format!(
            "{}{}",
            &text[..20],
            if &text[20..21] == "0" { "1" } else { "0" }
        ) + &text[21..];
        let changed = Cursor::new(changed).unwrap();
        let forged = Cursor::new("not a cursor of this host's").unwrap();
        let refused = [
            key.open(&cursor, &harbor(), &theo, NOW),
            key.open(&cursor, &cove, &mina, NOW),
            other_host.open(&cursor, &harbor(), &mina, NOW),
            key.open(&changed, &harbor(), &mina, NOW),
            key.open(&forged, &harbor(), &mina, NOW),
            key.open(&cursor, &harbor(), &mina, NOW + CURSOR_LASTS_MS),
            key.open(&cursor, &harbor(), &mina, NOW - CURSOR_AHEAD_MS - 1),
        ];
        assert_eq!(refused, [None; 7]);
    }

    /// A wait ends as soon as the organization stores something, and not
    /// before, unless its time is up.
    #[test]
    fn a_wait_ends_when_something_is_stored() {
        let wake = Arc::new(Wake::default());
        let seen = wake.count();
        let started = std::time::Instant::now();
        wake.wait_past(seen, Duration::from_millis(30));
        assert!(started.elapsed() >= Duration::from_millis(30));

        let rising = Arc::clone(&wake);
        let riser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            rising.rise();
        });
        let started = std::time::Instant::now();
        wake.wait_past(seen, Duration::from_secs(30));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(wake.count(), seen + 1);
        riser.join().unwrap();
    }
}
