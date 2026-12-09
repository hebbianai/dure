//! What a member's watch of an organization needs beside the core's rules
//! (#1405 point 11, D0 9.2): a wake for when the organization stores
//! something, the call that ends a removed device's connections, and a
//! cursor only this host can make.

use std::fmt::Write as _;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use dure_team::frame::Cursor;
use dure_team::host::{CursorAt, CursorFor, Cursors};
use dure_team::id::{DeviceId, OrgId};
use ring::aead;
use ring::rand::{SecureRandom as _, SystemRandom};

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

/// The version of a cursor's layout: the first byte of every one.
const CURSOR_VERSION: u8 = 2;

/// What a cursor's associated data begins with.
const CURSOR_PURPOSE: &[u8] = b"dure team watch cursor\0";

/// What a cursor's ciphertext holds: the log position and when it was given.
const CURSOR_PLAIN: usize = 8 + 8;

/// Bytes of a cursor: its version, its nonce, and the sealed position and
/// time with their tag. Every cursor is this long, whatever it holds.
const CURSOR_BYTES: usize = 1 + aead::NONCE_LEN + CURSOR_PLAIN + 16;

/// What seals this host's cursors: a key of its own, made when hosting
/// begins and kept nowhere. A cursor from before a restart no longer
/// opens, so its watcher starts again with a gap.
///
/// A cursor is sealed with ChaCha20-Poly1305 under a fresh random nonce, so
/// nothing of the position it holds shows, not even whether two cursors
/// hold the same one; whose watch it is goes in as associated data, so it
/// opens for that watcher alone.
pub(crate) struct CursorKey {
    key: aead::LessSafeKey,
    random: SystemRandom,
}

impl CursorKey {
    pub(crate) fn new() -> Self {
        let random = SystemRandom::new();
        let mut bytes = [0_u8; 32];
        random
            .fill(&mut bytes)
            .expect("the system gives random bytes");
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &bytes)
            .expect("32 bytes are a ChaCha20-Poly1305 key");
        Self {
            key: aead::LessSafeKey::new(key),
            random,
        }
    }

    /// The cursor that holds `seq` and `at_ms`, for `watcher` alone.
    pub(crate) fn seal_for(&self, watcher: &[u8], seq: u64, at_ms: i64) -> Cursor {
        let mut nonce = [0_u8; aead::NONCE_LEN];
        self.random
            .fill(&mut nonce)
            .expect("the system gives random bytes");
        let mut sealed = Vec::with_capacity(CURSOR_PLAIN + 16);
        sealed.extend_from_slice(&seq.to_be_bytes());
        sealed.extend_from_slice(&at_ms.to_be_bytes());
        let aad = aead::Aad::from(associated(watcher));
        self.key
            .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aad, &mut sealed)
            .expect("a cursor is far below what one key may seal");
        let mut text = String::with_capacity(CURSOR_BYTES * 2);
        for byte in [CURSOR_VERSION].iter().chain(&nonce).chain(&sealed) {
            write!(text, "{byte:02x}").expect("a string takes every byte");
        }
        Cursor::new(text).expect("a sealed cursor is within the bound")
    }

    /// The position and time `cursor` holds, if this host sealed it for
    /// `watcher`. Anything else is no cursor of the watcher's: forged,
    /// another's, changed, or from before a restart. How old it may be is
    /// the core's to judge.
    pub(crate) fn open_for(&self, watcher: &[u8], cursor: &Cursor) -> Option<(u64, i64)> {
        let bytes = decode(&String::from(cursor.clone()))?;
        let (version, rest) = bytes.split_first()?;
        let (nonce, sealed) = rest.split_at_checked(aead::NONCE_LEN)?;
        if *version != CURSOR_VERSION {
            return None;
        }
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut sealed = sealed.to_vec();
        let aad = aead::Aad::from(associated(watcher));
        let plain = self.key.open_in_place(nonce, aad, &mut sealed).ok()?;
        let (seq, at_ms) = plain.split_at_checked(8)?;
        Some((
            u64::from_be_bytes(seq.try_into().ok()?),
            i64::from_be_bytes(at_ms.try_into().ok()?),
        ))
    }
}

/// What a cursor's associated data holds: its purpose and version, and
/// whose watch it is.
fn associated(watcher: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(CURSOR_PURPOSE.len() + 1 + watcher.len());
    data.extend_from_slice(CURSOR_PURPOSE);
    data.push(CURSOR_VERSION);
    data.extend_from_slice(watcher);
    data
}

/// The core's port for a store's cursors: this host's key, shared by every
/// organization it hosts, each cursor bound to its own watcher.
pub(crate) struct SealedCursors(pub(crate) Arc<CursorKey>);

impl Cursors for SealedCursors {
    fn seal(&self, watcher: &CursorFor<'_>, at: CursorAt) -> Cursor {
        let bytes = self::watcher(watcher.organization, watcher.principal, watcher.device);
        self.0.seal_for(&bytes, at.seq, at.at_ms)
    }

    fn open(&self, watcher: &CursorFor<'_>, cursor: &Cursor) -> Option<CursorAt> {
        let bytes = self::watcher(watcher.organization, watcher.principal, watcher.device);
        let (seq, at_ms) = self.0.open_for(&bytes, cursor)?;
        Some(CursorAt { seq, at_ms })
    }
}

/// Whose watch a cursor is, as bytes: the organization, the principal and
/// the device, each ended by a zero byte, which no id holds.
pub(crate) fn watcher(
    organization: &OrgId,
    principal: &dure_team::id::PrincipalId,
    device: Option<&DeviceId>,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(96);
    for part in [
        organization.as_str(),
        principal.as_str(),
        device.map_or("", DeviceId::as_str),
    ] {
        bytes.extend_from_slice(part.as_bytes());
        bytes.push(0);
    }
    bytes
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

    fn mina() -> Vec<u8> {
        let principal = dure_team::id::PrincipalId::new("prn-mina").unwrap();
        watcher(&harbor(), &principal, Some(&device("mdev-mina")))
    }

    /// A cursor opens for the watcher it was sealed for, and for nobody
    /// else: not another device, person or organization, another host, nor
    /// one changed by a byte.
    #[test]
    fn a_cursor_opens_only_for_its_watcher() {
        let key = CursorKey::new();
        let cursor = key.seal_for(&mina(), 42, NOW);
        assert_eq!(key.open_for(&mina(), &cursor), Some((42, NOW)));

        let theo = dure_team::id::PrincipalId::new("prn-theo").unwrap();
        let mina_s = dure_team::id::PrincipalId::new("prn-mina").unwrap();
        let cove = OrgId::new(format!("org-{}", "c0".repeat(16))).unwrap();
        let others = [
            watcher(&harbor(), &mina_s, Some(&device("mdev-theo"))),
            watcher(&harbor(), &theo, Some(&device("mdev-mina"))),
            watcher(&harbor(), &mina_s, None),
            watcher(&cove, &mina_s, Some(&device("mdev-mina"))),
        ];
        for other in &others {
            assert_eq!(key.open_for(other, &cursor), None);
        }
        assert_eq!(CursorKey::new().open_for(&mina(), &cursor), None);
        let text = String::from(cursor.clone());
        for at in [0, 2, 30, text.len() - 1] {
            let mut changed = text.clone().into_bytes();
            changed[at] = if changed[at] == b'0' { b'1' } else { b'0' };
            let changed = Cursor::new(String::from_utf8(changed).unwrap()).unwrap();
            assert_eq!(key.open_for(&mina(), &changed), None, "byte {at}");
        }
        let forged = Cursor::new("not a cursor of this host's").unwrap();
        assert_eq!(key.open_for(&mina(), &forged), None);
    }

    /// A cursor shows nothing of what it holds: every one is as long, and
    /// two that hold the same position look nothing alike.
    #[test]
    fn a_cursor_shows_nothing_of_its_position() {
        let key = CursorKey::new();
        let early = String::from(key.seal_for(&mina(), 1, NOW));
        let late = String::from(key.seal_for(&mina(), u64::MAX, NOW));
        let again = String::from(key.seal_for(&mina(), 1, NOW));
        assert_eq!(early.len(), CURSOR_BYTES * 2);
        assert_eq!(late.len(), early.len());
        assert_ne!(early, again, "a fresh nonce each time");
        // Nothing past the version byte is the same in two seals of one
        // position, beyond what chance allows.
        let alike = early
            .bytes()
            .zip(again.bytes())
            .skip(2)
            .filter(|(a, b)| a == b)
            .count();
        assert!(alike < early.len() / 4, "{alike} hex digits alike");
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
