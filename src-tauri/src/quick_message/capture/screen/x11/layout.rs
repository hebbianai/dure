//! What the X server hands over of the screen, and the colours in it.

use super::super::{Area, Pixels, NOT_TAKEN};

/// What the screen showed in a place, as the server hands it over.
pub(in super::super) struct Shown {
    pub(super) layout: Layout,
    pub(super) area: Area,
    pub(super) data: Vec<u8>,
}

impl Shown {
    pub(in super::super) fn pixels(&self) -> Result<Pixels, String> {
        let (width, height) = (self.area.width as usize, self.area.height as usize);
        self.layout
            .read(width, height, &self.data)
            .ok_or_else(|| NOT_TAKEN.to_owned())
    }
}

/// How the X server hands over pixels.
pub(super) struct Layout {
    pub(super) bits: usize,
    /// Each row's length is a whole number of these, in bits.
    pub(super) pad: usize,
    pub(super) low_first: bool,
    /// Where red, green and blue lie in a pixel.
    pub(super) masks: [u32; 3],
}

impl Layout {
    /// None where a pixel is no whole number of bytes, as on displays of 256
    /// colours or fewer, or where the bytes end early.
    fn read(&self, width: usize, height: usize, data: &[u8]) -> Option<Pixels> {
        let bytes = self.bits / 8;
        let whole = matches!(bytes, 2..=4) && self.bits.is_multiple_of(8);
        if !whole || self.pad == 0 || self.masks.contains(&0) {
            return None;
        }
        let row = (width * self.bits).div_ceil(self.pad) * self.pad / 8;
        if data.len() < row * height {
            return None;
        }
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            let line = data.get(y * row..y * row + width * bytes)?;
            for pixel in line.chunks_exact(bytes) {
                let join = |value: u32, byte: &u8| (value << 8) | u32::from(*byte);
                let value = if self.low_first {
                    pixel.iter().rev().fold(0, join)
                } else {
                    pixel.iter().fold(0, join)
                };
                rgb.extend(self.masks.map(|mask| {
                    let most = u64::from(mask >> mask.trailing_zeros());
                    let part = u64::from((value & mask) >> mask.trailing_zeros());
                    ((part * 255 + most / 2) / most) as u8
                }));
            }
        }
        Some(Pixels { width, height, rgb })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pixel as a server of that byte order hands it over, `bytes` long.
    fn handed(value: u32, bytes: usize, low_first: bool) -> Vec<u8> {
        if low_first {
            value.to_le_bytes()[..bytes].to_vec()
        } else {
            value.to_be_bytes()[4 - bytes..].to_vec()
        }
    }

    #[test]
    fn a_known_colour_is_read_at_every_depth_in_either_byte_order() {
        // Bits a pixel, where its colours lie, the pixel, and what it shows.
        // The bits no colour holds are set: they mean nothing.
        let usual = [0xff_0000, 0xff00, 0xff];
        let turned = [0xff, 0xff00, 0xff_0000];
        let deep = [0x3ff0_0000, 0x000f_fc00, 0x3ff];
        let cases = [
            (32, usual, 0xff01_0203, [1, 2, 3]),
            (32, turned, 0xff01_0203, [3, 2, 1]),
            (24, usual, 0x01_0203, [1, 2, 3]),
            // Ten bits a colour.
            (32, deep, 0xfff0_0000, [255, 0, 0]),
            (32, deep, 0xc000_03ff, [0, 0, 255]),
            (32, deep, 0xc008_0000, [0, 128, 0]),
            // Five, six and five; and five of each.
            (16, [0xf800, 0x07e0, 0x001f], 0xf800, [255, 0, 0]),
            (16, [0xf800, 0x07e0, 0x001f], 0x07e0, [0, 255, 0]),
            (16, [0x7c00, 0x03e0, 0x001f], 0x801f, [0, 0, 255]),
            (16, [0x7c00, 0x03e0, 0x001f], 0xc000, [132, 0, 0]),
        ];
        for (bits, masks, value, shows) in cases {
            for low_first in [true, false] {
                let layout = Layout {
                    bits,
                    pad: 32,
                    low_first,
                    masks,
                };
                // Two rows of one pixel, each filled up to 4 bytes.
                let mut row = handed(value, bits / 8, low_first);
                row.resize(4, 7);
                let read = layout.read(1, 2, &[row.clone(), row].concat()).unwrap();
                let twice = [shows, shows].concat();
                assert_eq!(read.rgb, twice, "{bits} bits, {value:x}, {low_first}");
            }
        }
    }

    #[test]
    fn nothing_is_read_where_the_bytes_end_early_or_a_pixel_is_no_whole_number_of_them() {
        let layout = |bits, masks| Layout {
            bits,
            pad: 32,
            low_first: true,
            masks,
        };
        let usual = [0xff_0000, 0xff00, 0xff];
        assert!(layout(32, usual).read(2, 2, &[0; 16]).is_some());
        assert_eq!(layout(32, usual).read(2, 2, &[0; 15]), None);
        // However large a place was asked for, no room is made for it first.
        assert_eq!(layout(32, usual).read(65535, 65535, &[0; 16]), None);
        for bits in [1, 4, 8, 12, 40] {
            assert_eq!(layout(bits, usual).read(1, 1, &[0; 16]), None, "{bits}");
        }
        assert_eq!(layout(32, [0, 0xff00, 0xff]).read(1, 1, &[0; 16]), None);
    }
}
