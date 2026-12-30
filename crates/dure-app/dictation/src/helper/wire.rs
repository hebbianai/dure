//! What the microphone's helper tells Dure over their socket: first how
//! opening went, then the sound until Dure closes its side.
//!
//! Everything is sealed under the key of this one recording, which Dure hands
//! over beside the socket (`handover`). A socket alone can't show who reads it:
//! macOS can't give Dure one that a program Dure starts in that same instant is
//! sure not to inherit.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::Format;

pub type Key = [u8; 32];

/// Counts what was said, so that no two frames share a nonce and none can be
/// left out, repeated or moved.
struct Seal {
    cipher: Aes256Gcm,
    said: u64,
}

impl Seal {
    fn new(key: &Key) -> Self {
        Self {
            cipher: Aes256Gcm::new(key.into()),
            said: 0,
        }
    }

    fn close(&mut self, plain: &[u8]) -> io::Result<Vec<u8>> {
        let nonce = Nonce::from(self.next());
        self.cipher.encrypt(&nonce, plain).map_err(|_| malformed())
    }

    fn open(&mut self, sealed: &[u8]) -> io::Result<Vec<u8>> {
        let nonce = Nonce::from(self.next());
        self.cipher.decrypt(&nonce, sealed).map_err(|_| malformed())
    }

    fn next(&mut self) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&self.said.to_le_bytes());
        self.said += 1;
        nonce
    }
}

/// How long a close that macOS did not wake a read for keeps it waiting.
const CLOSE_STEP: Duration = Duration::from_millis(250);

/// More than a device hands over at once; a longer frame is no frame.
const LONGEST_FRAME: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// The microphone is open, and its sound follows.
    Opened(Format),
    /// The person has not allowed the microphone.
    NotAllowed,
    /// The system has no microphone.
    NoMicrophone,
    /// The device could not be opened, or stopped.
    Failed(String),
    Sound(Vec<f32>),
}

/// The helper's side.
pub struct Teller<W> {
    to: W,
    seal: Seal,
}

impl<W: Write> Teller<W> {
    pub fn new(to: W, key: &Key) -> Self {
        Self {
            to,
            seal: Seal::new(key),
        }
    }

    pub fn tell(&mut self, said: &Said) -> io::Result<()> {
        let sealed = self.seal.close(&said.encoded())?;
        let mut frame = (sealed.len() as u32).to_le_bytes().to_vec();
        frame.extend(sealed);
        self.to.write_all(&frame)
    }
}

/// Dure's side.
pub struct Hearer<R> {
    from: R,
    seal: Seal,
}

impl<R: Read> Hearer<R> {
    pub fn new(from: R, key: &Key) -> Self {
        Self {
            from,
            seal: Seal::new(key),
        }
    }

    /// The next thing that was said, or `None` once the helper has ended
    /// between two of them.
    pub fn hear(&mut self) -> io::Result<Option<Said>> {
        let mut length = [0u8; 4];
        if self.from.read(&mut length[..1])? == 0 {
            return Ok(None);
        }
        self.from.read_exact(&mut length[1..])?;
        let length = u32::from_le_bytes(length) as usize;
        if length > LONGEST_FRAME {
            return Err(malformed());
        }
        let mut sealed = vec![0u8; length];
        self.from.read_exact(&mut sealed)?;
        Said::decoded(&self.seal.open(&sealed)?)
            .ok_or_else(malformed)
            .map(Some)
    }
}

/// Waits until the other end closes its side of `socket`, and tells whether
/// it did: a word from it, a failed read or the end of `within` ends the wait
/// too. macOS can note a close and still leave a read that already sleeps on
/// the socket asleep, about once in a few thousand on a busy Mac. The next read
/// sees it, so this reads in short steps. It sets the socket's read timeout.
pub fn closes(socket: &UnixStream, within: Option<Duration>) -> bool {
    // macOS refuses a timeout once the other end has gone; a read then ends
    // at once.
    let _ = socket.set_read_timeout(Some(CLOSE_STEP));
    let started = Instant::now();
    let mut socket = socket;
    loop {
        match socket.read(&mut [0u8; 1]) {
            Ok(0) => return true,
            Ok(_) => return false,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) && within.is_none_or(|within| started.elapsed() < within) => {}
            Err(_) => return false,
        }
    }
}

impl Said {
    fn encoded(&self) -> Vec<u8> {
        match self {
            Self::Opened(format) => {
                let mut bytes = vec![0u8];
                bytes.extend(format.sample_rate.to_le_bytes());
                bytes.extend(format.channels.to_le_bytes());
                bytes
            }
            Self::NotAllowed => vec![1],
            Self::NoMicrophone => vec![4],
            Self::Failed(detail) => [&[2u8], detail.as_bytes()].concat(),
            Self::Sound(samples) => std::iter::once(3u8)
                .chain(samples.iter().flat_map(|sample| sample.to_le_bytes()))
                .collect(),
        }
    }

    fn decoded(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [0, a, b, c, d, e, f] => {
                let format = Format {
                    sample_rate: u32::from_le_bytes([*a, *b, *c, *d]),
                    channels: u16::from_le_bytes([*e, *f]),
                };
                (format.sample_rate != 0 && format.channels != 0).then_some(Self::Opened(format))
            }
            [1] => Some(Self::NotAllowed),
            [4] => Some(Self::NoMicrophone),
            [2, detail @ ..] => Some(Self::Failed(String::from_utf8_lossy(detail).into_owned())),
            [3, sound @ ..] if sound.len() % 4 == 0 => Some(Self::Sound(
                sound
                    .chunks_exact(4)
                    .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                    .collect(),
            )),
            _ => None,
        }
    }
}

fn malformed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not a frame of the helper")
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = [7; 32];

    fn wire(said: &[Said]) -> Vec<u8> {
        let mut wire = Vec::new();
        let mut teller = Teller::new(&mut wire, &KEY);
        said.iter().for_each(|said| teller.tell(said).unwrap());
        wire
    }

    #[test]
    fn what_is_said_arrives_as_it_was_said() {
        let said = [
            Said::Opened(Format {
                channels: 2,
                sample_rate: 48_000,
            }),
            Said::Sound(vec![0.5, -0.25]),
            Said::NotAllowed,
            Said::Failed("gone".into()),
            Said::NoMicrophone,
        ];
        let wire = wire(&said);
        let mut hearer = Hearer::new(wire.as_slice(), &KEY);
        for expected in said {
            assert_eq!(hearer.hear().unwrap(), Some(expected));
        }
        assert_eq!(hearer.hear().unwrap(), None);
    }

    #[test]
    fn without_the_key_nothing_can_be_heard_or_said() {
        let wire = wire(&[Said::Sound(vec![0.5; 64])]);
        assert!(
            !wire
                .windows(4)
                .any(|bytes| bytes == 0.5f32.to_le_bytes().as_slice())
        );
        assert!(Hearer::new(wire.as_slice(), &[8; 32]).hear().is_err());
    }

    #[test]
    fn a_frame_left_out_or_repeated_is_an_error() {
        let one = wire(&[Said::NotAllowed]);
        let both = wire(&[Said::NotAllowed, Said::NotAllowed]);
        assert!(Hearer::new(&both[one.len()..], &KEY).hear().is_err());
        let twice = [one.as_slice(), one.as_slice()].concat();
        let mut hearer = Hearer::new(twice.as_slice(), &KEY);
        assert_eq!(hearer.hear().unwrap(), Some(Said::NotAllowed));
        assert!(hearer.hear().is_err());
    }

    #[test]
    fn a_cut_a_long_and_an_unknown_frame_are_errors() {
        let whole = wire(&[Said::NotAllowed]);
        for wire in [&whole[..whole.len() - 1], &whole[..2], &[0xff; 8]] {
            assert!(Hearer::new(wire, &KEY).hear().is_err(), "{wire:?}");
        }
        for said in [&[3u8, 1, 2, 3][..], &[9], &[], &[0, 0, 0, 0, 0, 1, 0]] {
            assert_eq!(Said::decoded(said), None, "{said:?}");
        }
    }

    #[test]
    fn a_close_ends_the_wait_and_so_do_a_word_and_the_time() {
        let (dure, helper) = UnixStream::pair().unwrap();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(CLOSE_STEP * 2);
            dure.shutdown(std::net::Shutdown::Both).unwrap();
        });
        assert!(closes(&helper, Some(Duration::from_secs(10))));
        closing.join().unwrap();

        let (dure, helper) = UnixStream::pair().unwrap();
        drop(dure);
        assert!(closes(&helper, Some(Duration::from_secs(10))));

        let (mut dure, helper) = UnixStream::pair().unwrap();
        dure.write_all(&[1]).unwrap();
        assert!(!closes(&helper, None));

        let (_dure, helper) = UnixStream::pair().unwrap();
        let started = Instant::now();
        assert!(!closes(&helper, Some(Duration::ZERO)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
