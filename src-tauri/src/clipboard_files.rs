//! Read copied files or a pasted picture from the Linux GTK clipboard.
//!
//! WebKitGTK 2.50.x (`webkit2gtk-4.1`, shipped on Ubuntu 24.04 / Debian 12)
//! leaves `ClipboardEvent.clipboardData.files` empty for both copied files
//! (`text/uri-list` with stripped `file://` URIs) and screenshots (`image/png`).
//! The frontend calls `read_clipboard_files` only when a Linux paste event
//! matches one of those shapes, keeping the single intake and limits shared
//! with file drops (`dure_private_files`).

use crate::dropped_files::DroppedFilePayload;
use base64::Engine;
use dure_private_files::{MAX_BYTES, MAX_FILES, MAX_FILE_NAME_BYTES};
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug)]
struct RawPixels {
    width: u32,
    height: u32,
    channels: u8,
    rowstride: usize,
    bytes: Vec<u8>,
}

#[derive(Debug)]
enum ClipboardImageData {
    Png(Vec<u8>),
    Pixels(RawPixels),
}

#[derive(Debug, Default)]
struct ClipboardSnapshot {
    uris: Vec<String>,
    text: Option<String>,
    image: Option<ClipboardImageData>,
}

/// Snapshot the GTK clipboard on the GTK main thread, then read any local files
/// and encode payloads on the caller's async worker thread so the UI loop is
/// never blocked on disk I/O or PNG encoding.
pub(crate) fn read<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<Vec<DroppedFilePayload>, String> {
    let snapshot = snapshot_gtk_clipboard(app)?;
    resolve_snapshot(snapshot)
}

fn snapshot_gtk_clipboard<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<ClipboardSnapshot, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = sender.send(capture_gtk_clipboard());
    })
    .map_err(|error| format!("clipboard_main_thread_failed: {error}"))?;
    receiver
        .recv()
        .map_err(|error| format!("clipboard_snapshot_failed: {error}"))
}

fn capture_gtk_clipboard() -> ClipboardSnapshot {
    let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    let Some(targets) = clipboard.wait_for_targets() else {
        return ClipboardSnapshot::default();
    };
    let has_uri_list = targets.iter().any(|atom| atom.name() == "text/uri-list");
    let has_png = targets.iter().any(|atom| atom.name() == "image/png");
    let has_image = has_png || targets.iter().any(|atom| atom.name().starts_with("image/"));

    if !has_uri_list && !has_image {
        return ClipboardSnapshot::default();
    }

    let uris = if has_uri_list {
        clipboard
            .wait_for_uris()
            .into_iter()
            .map(|uri| uri.to_string())
            .collect()
    } else {
        Vec::new()
    };

    // File copies never fall back to an icon image.
    if uris.iter().any(|uri| is_file_uri(uri)) {
        return ClipboardSnapshot {
            uris,
            text: None,
            image: None,
        };
    }

    if !has_image {
        return ClipboardSnapshot::default();
    }

    let text = clipboard.wait_for_text().map(|value| value.to_string());
    let image = capture_gtk_image(&clipboard, has_png);
    ClipboardSnapshot { uris, text, image }
}

fn capture_gtk_image(clipboard: &gtk::Clipboard, has_png: bool) -> Option<ClipboardImageData> {
    if has_png {
        if let Some(selection) = clipboard.wait_for_contents(&gtk::gdk::Atom::intern("image/png")) {
            let bytes = selection.data();
            if bytes.starts_with(PNG_MAGIC) {
                return Some(ClipboardImageData::Png(bytes));
            }
        }
    }
    let pixbuf = clipboard.wait_for_image()?;
    let width = u32::try_from(pixbuf.width()).ok()?;
    let height = u32::try_from(pixbuf.height()).ok()?;
    let channels = u8::try_from(pixbuf.n_channels()).ok()?;
    let rowstride = usize::try_from(pixbuf.rowstride()).ok()?;
    if width == 0 || height == 0 || pixbuf.bits_per_sample() != 8 || !matches!(channels, 3 | 4) {
        return None;
    }
    let bytes = pixbuf.read_pixel_bytes().as_ref().to_vec();
    Some(ClipboardImageData::Pixels(RawPixels {
        width,
        height,
        channels,
        rowstride,
        bytes,
    }))
}

fn resolve_snapshot(snapshot: ClipboardSnapshot) -> Result<Vec<DroppedFilePayload>, String> {
    let file_uris: Vec<&str> = snapshot
        .uris
        .iter()
        .map(String::as_str)
        .filter(|uri| is_file_uri(uri))
        .collect();
    if !file_uris.is_empty() {
        return read_file_uris(&file_uris);
    }

    let Some(image) = snapshot.image else {
        return Ok(Vec::new());
    };

    // Words win over a preview image (such as a copied spreadsheet cell),
    // unless the only words are the picture's own URI.
    if let Some(words) = snapshot
        .text
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let single_uri = (snapshot.uris.len() == 1).then(|| snapshot.uris[0].trim());
        if single_uri != Some(words) {
            return Ok(Vec::new());
        }
    }

    let png_bytes = encode_image(image)?;
    if png_bytes.is_empty() {
        return Ok(Vec::new());
    }
    if png_bytes.len() > MAX_BYTES {
        return Err("file_too_large:image.png".to_string());
    }
    Ok(vec![DroppedFilePayload {
        file_name: "image.png".to_string(),
        data_b64: base64::engine::general_purpose::STANDARD.encode(png_bytes),
    }])
}

fn is_file_uri(uri: &str) -> bool {
    uri.trim()
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
}

fn parse_local_file_uri(uri: &str) -> Option<PathBuf> {
    let trimmed = uri.trim();
    let rest = trimmed
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("file://"))
        .map(|_| &trimmed[7..])?;
    let slash = rest.find('/')?;
    let authority = &rest[..slash];
    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let encoded_path = &rest[slash..];
    let decoded = percent_decode(encoded_path)?;
    if decoded.is_empty() || decoded.contains(&0) {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

fn percent_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_nibble(bytes[index + 1])?;
            let low = hex_nibble(bytes[index + 2])?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn file_name_for_path(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    if name.is_empty() || name.len() > MAX_FILE_NAME_BYTES {
        return None;
    }
    Some(name.to_string())
}

fn read_file_uris(uris: &[&str]) -> Result<Vec<DroppedFilePayload>, String> {
    if uris.len() > MAX_FILES {
        return Err("too_many_files".to_string());
    }

    let mut targets = Vec::with_capacity(uris.len());
    let mut declared_total: u64 = 0;
    for uri in uris {
        let path = parse_local_file_uri(uri).ok_or_else(|| "invalid_file:".to_string())?;
        let file_name = file_name_for_path(&path).ok_or_else(|| "invalid_file:".to_string())?;
        let metadata = fs::metadata(&path).map_err(|_| format!("invalid_file:{file_name}"))?;
        if !metadata.is_file() {
            return Err(format!("invalid_file:{file_name}"));
        }
        let size = metadata.len();
        if size > MAX_BYTES as u64 {
            return Err(format!("file_too_large:{file_name}"));
        }
        declared_total = declared_total
            .checked_add(size)
            .ok_or_else(|| "total_too_large".to_string())?;
        if declared_total > MAX_BYTES as u64 {
            return Err("total_too_large".to_string());
        }
        targets.push((path, file_name));
    }

    let mut payloads = Vec::with_capacity(targets.len());
    let mut total_bytes: usize = 0;
    for (path, file_name) in targets {
        let file = fs::File::open(&path).map_err(|_| format!("invalid_file:{file_name}"))?;
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(format!("invalid_file:{file_name}"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| format!("invalid_file:{file_name}"))?;
        if bytes.len() > MAX_BYTES {
            return Err(format!("file_too_large:{file_name}"));
        }
        total_bytes = total_bytes
            .checked_add(bytes.len())
            .ok_or_else(|| "total_too_large".to_string())?;
        if total_bytes > MAX_BYTES {
            return Err("total_too_large".to_string());
        }
        payloads.push(DroppedFilePayload {
            file_name,
            data_b64: base64::engine::general_purpose::STANDARD.encode(&bytes),
        });
    }

    Ok(payloads)
}

fn encode_image(image: ClipboardImageData) -> Result<Vec<u8>, String> {
    match image {
        ClipboardImageData::Png(bytes) => Ok(bytes),
        ClipboardImageData::Pixels(pixels) => encode_raw_pixels_png(&pixels),
    }
}

fn encode_raw_pixels_png(pixels: &RawPixels) -> Result<Vec<u8>, String> {
    let color = match pixels.channels {
        3 => png::ColorType::Rgb,
        4 => png::ColorType::Rgba,
        _ => return Err("invalid_file:image.png".to_string()),
    };
    let row_bytes = (pixels.width as usize)
        .checked_mul(pixels.channels as usize)
        .ok_or_else(|| "invalid_file:image.png".to_string())?;
    if pixels.rowstride < row_bytes {
        return Err("invalid_file:image.png".to_string());
    }
    let required = (pixels.height as usize)
        .checked_sub(1)
        .and_then(|rows| rows.checked_mul(pixels.rowstride))
        .and_then(|offset| offset.checked_add(row_bytes))
        .ok_or_else(|| "invalid_file:image.png".to_string())?;
    if pixels.bytes.len() < required {
        return Err("invalid_file:image.png".to_string());
    }
    let packed_len = row_bytes
        .checked_mul(pixels.height as usize)
        .ok_or_else(|| "invalid_file:image.png".to_string())?;
    let mut packed = Vec::with_capacity(packed_len);
    for row in 0..pixels.height as usize {
        let start = row * pixels.rowstride;
        packed.extend_from_slice(&pixels.bytes[start..start + row_bytes]);
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, pixels.width, pixels.height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|_| "invalid_file:image.png".to_string())?;
        writer
            .write_image_data(&packed)
            .map_err(|_| "invalid_file:image.png".to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn file_uri(path: &Path) -> String {
        let raw = path.to_str().unwrap();
        let mut encoded = String::from("file://");
        for byte in raw.as_bytes() {
            if matches!(byte, b' ' | b'%' | b'#') {
                encoded.push_str(&format!("%{byte:02X}"));
            } else {
                encoded.push(*byte as char);
            }
        }
        encoded
    }

    #[test]
    fn reads_local_copied_files_including_percent_encoded_names() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("my report #1.pdf");
        let notes = dir.path().join("notes.txt");
        fs::write(&pdf, b"%PDF-1.4").unwrap();
        fs::write(&notes, b"hello").unwrap();

        let payloads = resolve_snapshot(ClipboardSnapshot {
            uris: vec![file_uri(&pdf), file_uri(&notes)],
            text: Some(format!("{}\n{}", pdf.display(), notes.display())),
            image: None,
        })
        .unwrap();

        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0].file_name, "my report #1.pdf");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&payloads[0].data_b64)
                .unwrap(),
            b"%PDF-1.4"
        );
        assert_eq!(payloads[1].file_name, "notes.txt");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&payloads[1].data_b64)
                .unwrap(),
            b"hello"
        );
    }

    #[test]
    fn rejects_remote_file_authority_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_snapshot(ClipboardSnapshot {
                uris: vec!["file://remote.invalid/etc/passwd".to_string()],
                ..Default::default()
            })
            .unwrap_err(),
            "invalid_file:"
        );
        assert!(resolve_snapshot(ClipboardSnapshot {
            uris: vec![file_uri(dir.path())],
            ..Default::default()
        })
        .unwrap_err()
        .starts_with("invalid_file:"));
    }

    #[test]
    fn rejects_too_many_or_oversized_files_before_reading() {
        let dir = tempfile::tempdir().unwrap();
        let mut uris = Vec::new();
        for index in 0..=MAX_FILES {
            let path = dir.path().join(format!("f{index}.txt"));
            fs::write(&path, b"x").unwrap();
            uris.push(file_uri(&path));
        }
        assert_eq!(
            resolve_snapshot(ClipboardSnapshot {
                uris,
                ..Default::default()
            })
            .unwrap_err(),
            "too_many_files"
        );

        let large = dir.path().join("huge.bin");
        let mut file = fs::File::create(&large).unwrap();
        file.write_all(b"x").unwrap();
        file.set_len(MAX_BYTES as u64 + 1).unwrap();
        assert_eq!(
            resolve_snapshot(ClipboardSnapshot {
                uris: vec![file_uri(&large)],
                ..Default::default()
            })
            .unwrap_err(),
            "file_too_large:huge.bin"
        );
    }

    #[test]
    fn encodes_screenshot_and_lets_spreadsheet_words_win() {
        let pixels = RawPixels {
            width: 2,
            height: 2,
            channels: 4,
            rowstride: 12, // padded stride
            bytes: vec![255; 24],
        };
        let shot = resolve_snapshot(ClipboardSnapshot {
            uris: Vec::new(),
            text: None,
            image: Some(ClipboardImageData::Pixels(pixels)),
        })
        .unwrap();
        assert_eq!(shot.len(), 1);
        assert_eq!(shot[0].file_name, "image.png");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&shot[0].data_b64)
            .unwrap();
        assert!(decoded.starts_with(PNG_MAGIC));

        // Spreadsheet cell: text alongside image -> words win.
        let cell = resolve_snapshot(ClipboardSnapshot {
            uris: Vec::new(),
            text: Some("42".to_string()),
            image: Some(ClipboardImageData::Png(decoded.clone())),
        })
        .unwrap();
        assert!(cell.is_empty());

        // Web Copy Image: text matches the single image URI -> picture wins.
        let web = resolve_snapshot(ClipboardSnapshot {
            uris: vec!["https://example.test/shot.png".to_string()],
            text: Some("https://example.test/shot.png".to_string()),
            image: Some(ClipboardImageData::Png(decoded.clone())),
        })
        .unwrap();
        assert_eq!(web.len(), 1);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&web[0].data_b64)
                .unwrap(),
            decoded
        );
    }
}
