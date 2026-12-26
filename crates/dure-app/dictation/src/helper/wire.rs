//! What the microphone's helper tells Dure over their socket: first how
//! opening went, then the sound until Dure closes its side.

use std::io::{self, Read, Write};

use crate::Format;

/// More than a device hands over at once; a longer frame is no frame.
const LONGEST_FRAME: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// The microphone is open, and its sound follows.
    Opened(Format),
    /// The person has not allowed the microphone.
    NotAllowed,
    /// The device could not be opened, or stopped.
    Failed(String),
    Sound(Vec<f32>),
}

impl Said {
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        let (tag, body) = match self {
            Self::Opened(format) => {
                let mut body = format.sample_rate.to_le_bytes().to_vec();
                body.extend(format.channels.to_le_bytes());
                (0u8, body)
            }
            Self::NotAllowed => (1, Vec::new()),
            Self::Failed(detail) => (2, detail.as_bytes().to_vec()),
            Self::Sound(samples) => (
                3,
                samples
                    .iter()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect(),
            ),
        };
        let mut frame = Vec::with_capacity(body.len() + 5);
        frame.push(tag);
        frame.extend((body.len() as u32).to_le_bytes());
        frame.extend(body);
        to.write_all(&frame)
    }

    /// The next thing that was said, or `None` once the helper has ended
    /// between two of them.
    pub fn read(from: &mut impl Read) -> io::Result<Option<Self>> {
        let mut tag = [0u8; 1];
        if from.read(&mut tag)? == 0 {
            return Ok(None);
        }
        let mut length = [0u8; 4];
        from.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if length > LONGEST_FRAME {
            return Err(malformed());
        }
        let mut body = vec![0u8; length];
        from.read_exact(&mut body)?;
        match (tag[0], body.as_slice()) {
            (0, [a, b, c, d, e, f]) => {
                let format = Format {
                    sample_rate: u32::from_le_bytes([*a, *b, *c, *d]),
                    channels: u16::from_le_bytes([*e, *f]),
                };
                if format.sample_rate == 0 || format.channels == 0 {
                    return Err(malformed());
                }
                Ok(Some(Self::Opened(format)))
            }
            (1, []) => Ok(Some(Self::NotAllowed)),
            (2, detail) => Ok(Some(Self::Failed(
                String::from_utf8_lossy(detail).into_owned(),
            ))),
            (3, sound) if sound.len() % 4 == 0 => Ok(Some(Self::Sound(
                sound
                    .chunks_exact(4)
                    .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                    .collect(),
            ))),
            _ => Err(malformed()),
        }
    }
}

fn malformed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not a frame of the helper")
}

#[cfg(test)]
mod tests {
    use super::*;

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
        ];
        let mut wire = Vec::new();
        said.iter().for_each(|said| said.write(&mut wire).unwrap());
        let mut from = wire.as_slice();
        for expected in said {
            assert_eq!(Said::read(&mut from).unwrap(), Some(expected));
        }
        assert_eq!(Said::read(&mut from).unwrap(), None);
    }

    #[test]
    fn a_cut_a_long_and_an_unknown_frame_are_errors() {
        for wire in [
            &[3u8, 8, 0, 0, 0, 1, 2][..],
            &[3, 0xff, 0xff, 0xff, 0xff],
            &[3, 3, 0, 0, 0, 1, 2, 3],
            &[9, 0, 0, 0, 0],
            &[0, 6, 0, 0, 0, 0, 0, 0, 0, 1, 0],
        ] {
            assert!(Said::read(&mut &wire[..]).is_err(), "{wire:?}");
        }
    }
}
