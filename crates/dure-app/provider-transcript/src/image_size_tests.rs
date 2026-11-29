use super::*;

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let joined = group
            .iter()
            .enumerate()
            .fold(0u32, |joined, (place, byte)| {
                joined | u32::from(*byte) << (16 - 8 * place)
            });
        for place in 0..4 {
            text.push(if place <= group.len() {
                ALPHABET[(joined >> (18 - 6 * place) & 0x3f) as usize] as char
            } else {
                '='
            });
        }
    }
    text
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0]);
    bytes
}

#[test]
fn the_base64_prefix_decodes_whole_bytes_up_to_its_bound() {
    assert_eq!(decoded_prefix(&base64(b"Image"), 64), b"Image");
    assert_eq!(decoded_prefix(&base64(b"Image"), 3), b"Ima");
    // Padding or anything outside the alphabet ends it.
    assert_eq!(decoded_prefix("QUJD QUJD", 64), b"ABC");
}

#[test]
fn png_and_gif_name_their_size_up_front() {
    assert_eq!(
        image_size("image/png", &base64(&png(960, 540))),
        Some((960, 540))
    );
    assert_eq!(
        image_size("image/gif", &base64(b"GIF89a\x80\x02\xe0\x01\0\0")),
        Some((640, 480))
    );
    // The type names the header to read.
    assert_eq!(image_size("image/jpeg", &base64(&png(960, 540))), None);
}

#[test]
fn each_webp_kind_names_its_size() {
    let riff = |chunk: &[u8], body: &[u8]| {
        let mut bytes = b"RIFF\0\0\0\0WEBP".to_vec();
        bytes.extend(chunk);
        bytes.extend([0; 4]);
        bytes.extend(body);
        base64(&bytes)
    };
    let mut lossy = vec![0, 0, 0, 0x9d, 0x01, 0x2a];
    lossy.extend((390u16).to_le_bytes());
    lossy.extend((844u16).to_le_bytes());
    assert_eq!(
        image_size("image/webp", &riff(b"VP8 ", &lossy)),
        Some((390, 844))
    );
    let packed: u32 = (1600 - 1) | (300 - 1) << 14;
    let mut lossless = vec![0x2f];
    lossless.extend(packed.to_le_bytes());
    assert_eq!(
        image_size("image/webp", &riff(b"VP8L", &lossless)),
        Some((1600, 300))
    );
    let mut extended = vec![0; 4];
    extended.extend(&(2559u32).to_le_bytes()[..3]);
    extended.extend(&(1639u32).to_le_bytes()[..3]);
    assert_eq!(
        image_size("image/webp", &riff(b"VP8X", &extended)),
        Some((2560, 1640))
    );
}

#[test]
fn a_jpeg_names_its_size_after_its_metadata_segments() {
    let mut bytes = vec![0xff, 0xd8];
    // APP0 and a long APP1, as a photo's metadata is.
    bytes.extend([0xff, 0xe0, 0, 16]);
    bytes.extend([0; 14]);
    let exif = 20_000u16;
    bytes.extend([0xff, 0xe1]);
    bytes.extend(exif.to_be_bytes());
    bytes.extend(vec![0; exif as usize - 2]);
    // A Huffman table sits in the start-of-frame range and is not one.
    bytes.extend([0xff, 0xc4, 0, 3, 0]);
    bytes.extend([0xff, 0xc2, 0, 17, 8]);
    bytes.extend(540u16.to_be_bytes());
    bytes.extend(960u16.to_be_bytes());
    assert_eq!(image_size("image/jpeg", &base64(&bytes)), Some((960, 540)));
}

#[test]
fn a_header_cut_short_or_naming_no_size_names_none() {
    let whole = base64(&png(960, 540));
    assert_eq!(image_size("image/png", &whole[..20]), None);
    assert_eq!(image_size("image/png", &base64(&png(0, 540))), None);
    assert_eq!(
        image_size("image/jpeg", &base64(&[0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff])),
        None
    );
    assert_eq!(image_size("image/tiff", &whole), None);
    assert_eq!(image_size("image/png", "bm90IGFuIGltYWdl"), None);
}
