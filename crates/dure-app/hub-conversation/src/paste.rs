//! A picture a phone pastes into a session's terminal (#1779), wherever the
//! session runs: the desktop hub saves it for its own sessions
//! (`dure-phone-hub`'s `session_file`), and `hmux mobile-gateway` saves it on
//! a server the phone reaches over SSH. Both read it, save it and give it to
//! the session by this one sequence, and answer in
//! `dure_hub_protocol::session_file`'s shape. The answer is the path the
//! session's program reads the picture by, which the phone types into the
//! terminal as a paste.
//!
//! # The order ([`receive`])
//!
//! 1. The header's bounds. A header past them is refused and nothing after
//!    it is read: its frame could be anything.
//! 2. The header's type.
//! 3. What the side decides without the picture (`admit`): whose session it
//!    is, who may paste, and the phone's budget, which only a well-formed
//!    paste spends.
//!
//!    A refusal at 2 or 3 reads the picture off first, without keeping it,
//!    so a phone that is still sending hears why.
//! 4. The picture itself, as a prompt's pictures are read
//!    (`prompt_image::read_image`): its length, its type by its bytes and its
//!    pixels.
//! 5. The side's `save`, which for a session it routes to is
//!    [`save_and_route`].
//!
//! # An older phone's paste ([`receive_file`])
//!
//! A phone that predates the picture's own frame sends the file as one
//! frame of a name and its base64 bytes (`StageSessionFileV1`). That frame is
//! read within its own bound, its bytes decoded, and then taken by the same
//! sequence as a picture sent the newer way: the header it would have sent
//! (the type its bytes show, its length) through steps 1 to 5. The name it
//! wrote is never used.
//!
//! # Where it lands ([`save_and_route`])
//!
//! - It needs room past the disk's floor (`dure_private_files::FREE_SPACE_FLOOR`).
//! - It goes in a new private folder of the system's temporary folder
//!   (`PrivateFiles::for_a_paste`), as a paste into the desktop's terminal does.
//! - It is named by the type its bytes show (`0-pasted-image.png`), never by
//!   anything the phone wrote.
//! - The session's route then gives it to the session's program, which, past
//!   an SSH hop in its terminal, gets a copy of its own there.
//! - A picture the route did not take goes at once. One it took stays in the
//!   temporary folder, which the system clears.

use base64::Engine as _;
use dure_hub_protocol::prompt_image::{self, PromptImageHeader, PromptImageType};
use dure_hub_protocol::session_file::{self, SessionFileResult};
use dure_private_files::{PrivateFiles, has_room_for, paste_root};
use std::io::Read;

/// What a pasted picture is called before the type its bytes show, as a
/// paste into the desktop's terminal calls its file.
const PASTED_NAME: &str = "pasted-image";

/// Read the picture that follows a paste's request on `stream` and save it,
/// in the order the module describes.
///
/// `admit` is the side's own decision before the picture is read; what it
/// gives goes on to `save`. Its refusal comes back as `Err`, once the picture
/// has been read off. Every other answer, a refusal of the picture included,
/// is `Ok`.
///
/// # Errors
/// `admit`'s refusal.
pub fn receive<A, E>(
    stream: &mut impl Read,
    image: &PromptImageHeader,
    admit: impl FnOnce() -> Result<A, E>,
    save: impl FnOnce(A, PromptImageType, &[u8]) -> SessionFileResult,
) -> Result<SessionFileResult, E> {
    take(image, Picture::Framed(stream), admit, save)
}

/// Read the file an older phone sends after a `StageSessionFileV1` greeting
/// and take it as [`receive`] takes a picture, by the header it would have
/// sent (the module's "An older phone's paste").
///
/// # Errors
/// `admit`'s refusal.
pub fn receive_file<A, E>(
    stream: &mut impl Read,
    admit: impl FnOnce() -> Result<A, E>,
    save: impl FnOnce(A, PromptImageType, &[u8]) -> SessionFileResult,
) -> Result<SessionFileResult, E> {
    let file = match session_file::read_file(stream) {
        Ok(file) => file,
        Err(error) => return Ok(SessionFileResult::refused(error.to_string())),
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(file.data_b64) else {
        return Ok(SessionFileResult::refused(
            "The pasted file could not be read",
        ));
    };
    // A file whose bytes show no picture is announced by a type the checks
    // refuse, as a phone's header of such a type is.
    let header = PromptImageHeader {
        media_type: PromptImageType::sniff(&bytes)
            .map_or("application/octet-stream", PromptImageType::media_type)
            .to_string(),
        bytes: bytes.len() as u64,
    };
    take(
        &header,
        Picture::<std::io::Empty>::Read(&bytes),
        admit,
        save,
    )
}

/// Where a paste's picture is: still on the phone's stream, in its own
/// frame, or already read.
enum Picture<'a, R> {
    Framed(&'a mut R),
    Read(&'a [u8]),
}

impl<'a, R: Read> Picture<'a, R> {
    /// Read it off without keeping it, so a phone still sending hears why.
    fn skip(self, image: &PromptImageHeader) {
        if let Self::Framed(stream) = self {
            let _ = prompt_image::skip_image(stream, image);
        }
    }

    /// It, once it is the picture `image` announced.
    fn read(
        self,
        image: &PromptImageHeader,
        kind: PromptImageType,
    ) -> Result<std::borrow::Cow<'a, [u8]>, prompt_image::PromptImageError> {
        match self {
            Self::Framed(stream) => {
                prompt_image::read_image(stream, image, kind).map(std::borrow::Cow::Owned)
            }
            Self::Read(bytes) => prompt_image::check_image(bytes, image, kind)
                .map(|()| std::borrow::Cow::Borrowed(bytes)),
        }
    }
}

/// Steps 1 to 5 of the module's order, for a picture wherever it is.
fn take<A, E, R: Read>(
    image: &PromptImageHeader,
    picture: Picture<'_, R>,
    admit: impl FnOnce() -> Result<A, E>,
    save: impl FnOnce(A, PromptImageType, &[u8]) -> SessionFileResult,
) -> Result<SessionFileResult, E> {
    let headers = std::slice::from_ref(image);
    if let Err(error) = prompt_image::check_bounds(headers) {
        return Ok(SessionFileResult::refused(error.to_string()));
    }
    let kind = match prompt_image::check_types(headers) {
        Ok(kinds) => kinds[0],
        Err(error) => {
            picture.skip(image);
            return Ok(SessionFileResult::refused(error.to_string()));
        }
    };
    let admitted = match admit() {
        Ok(admitted) => admitted,
        Err(refusal) => {
            picture.skip(image);
            return Err(refusal);
        }
    };
    Ok(match picture.read(image, kind) {
        Ok(bytes) => save(admitted, kind, &bytes),
        Err(error) => SessionFileResult::refused(error.to_string()),
    })
}

/// Why a session's route did not take the files it was given.
#[derive(Debug, PartialEq, Eq)]
pub enum NotRouted {
    /// The session, its process or the SSH hop in its terminal is no longer
    /// the one the request named.
    Changed,
    /// The route failed: its code, without the detail after it, since an SSH
    /// hop's error carries its whole stderr.
    Failed(String),
}

impl NotRouted {
    /// What a route's error (`hmux_client::session_files::route_files`) says.
    #[must_use]
    pub fn from_route_error(error: &str) -> Self {
        match error.split(':').next().unwrap_or_default() {
            "session_file_session_changed"
            | "session_file_process_changed"
            | "session_file_ssh_changed" => Self::Changed,
            code => Self::Failed(code.chars().take(120).collect()),
        }
    }
}

/// Save `bytes`, a picture of type `kind` that [`receive`] checked, and give
/// it to the session with `route`. `route` takes the saved file's path and
/// answers the path the session's program reads it by, or the route's error.
#[must_use]
pub fn save_and_route(
    kind: PromptImageType,
    bytes: &[u8],
    route: impl FnOnce(Vec<String>) -> Result<Vec<String>, String>,
) -> SessionFileResult {
    if !has_room_for(&paste_root(), bytes.len() as u64) {
        return SessionFileResult::refused("This computer is short of disk space for the picture");
    }
    // Dropped unkept on any refusal below, which removes it.
    let mut saved = match PrivateFiles::for_a_paste() {
        Ok(saved) => saved,
        Err(detail) => return SessionFileResult::refused(detail),
    };
    let path = match saved.add(&format!("{PASTED_NAME}.{}", kind.extension()), bytes) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(detail) => return SessionFileResult::refused(detail),
    };
    match route(vec![path]).map(<[String; 1]>::try_from) {
        Ok(Ok([path])) => {
            let _ = saved.keep();
            SessionFileResult::Saved { path }
        }
        Ok(Err(_)) => {
            SessionFileResult::refused("The session's Host did not give one path for the picture")
        }
        Err(error) => route_refusal(&error),
    }
}

/// The refusal of a pasted picture a session's route did not take: whether
/// the session changed, or the route's code, never the detail after it.
#[must_use]
pub fn route_refusal(error: &str) -> SessionFileResult {
    match NotRouted::from_route_error(error) {
        NotRouted::Changed => SessionFileResult::refused(
            "The session's process changed since this terminal was opened. Open it again",
        ),
        NotRouted::Failed(code) => SessionFileResult::refused(format!(
            "The picture could not be given to the session ({code})"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::prompt_image::test_pictures::{jpeg, png};
    use dure_hub_protocol::prompt_image::{
        MAX_MEDIA_TYPE_BYTES, MAX_PROMPT_IMAGE_BYTES, write_image,
    };

    fn header(media_type: &str, bytes: &[u8]) -> PromptImageHeader {
        PromptImageHeader {
            media_type: media_type.into(),
            bytes: bytes.len() as u64,
        }
    }

    fn framed(picture: &[u8]) -> Vec<u8> {
        let mut stream = Vec::new();
        write_image(&mut stream, picture).unwrap();
        stream
    }

    fn saved(_: (), kind: PromptImageType, bytes: &[u8]) -> SessionFileResult {
        SessionFileResult::Saved {
            path: format!("{}:{}", kind.extension(), bytes.len()),
        }
    }

    /// The answer, and how many of the bytes sent were left unread.
    fn receiving(
        image: &PromptImageHeader,
        picture: &[u8],
        admit: Result<(), &'static str>,
    ) -> (Result<SessionFileResult, &'static str>, usize) {
        let sent = framed(picture);
        let mut stream = sent.as_slice();
        let answer = receive(&mut stream, image, || admit, saved);
        (answer, stream.len())
    }

    fn refused(answer: &Result<SessionFileResult, &str>) -> String {
        match answer {
            Ok(SessionFileResult::Refused { detail, .. }) => detail.clone(),
            other => panic!("not refused: {other:?}"),
        }
    }

    /// The answer to an older phone's file of `name` and `bytes`, and how
    /// many of the bytes sent were left unread.
    fn receiving_file(
        name: &str,
        bytes: &[u8],
        admit: Result<(), &'static str>,
    ) -> (Result<SessionFileResult, &'static str>, usize) {
        let mut sent = Vec::new();
        session_file::write_file(
            &mut sent,
            &session_file::SessionFile {
                file_name: name.into(),
                data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
            },
        )
        .unwrap();
        let mut stream = sent.as_slice();
        let answer = receive_file(&mut stream, || admit, saved);
        (answer, stream.len())
    }

    /// An older phone's file is taken as the picture its bytes show, whatever
    /// it was called, and read off whole whatever the answer.
    #[test]
    fn an_older_phones_file_is_taken_as_the_picture_its_bytes_show() {
        let picture = jpeg(800, 600);
        let (answer, unread) = receiving_file("Screenshot.png", &picture, Ok(()));
        assert_eq!(
            answer,
            Ok(SessionFileResult::Saved {
                path: format!("jpg:{}", picture.len())
            })
        );
        assert_eq!(unread, 0);

        let (answer, unread) = receiving_file("pasted.png", &picture, Err("not yours"));
        assert_eq!(answer, Err("not yours"));
        assert_eq!(unread, 0);
    }

    /// What is no picture, or a picture past the pixels a prompt takes, is
    /// refused by the checks a picture sent the newer way meets; only one the
    /// checks pass reaches the side's own decision.
    #[test]
    fn an_older_phones_file_meets_the_pictures_checks() {
        let (answer, unread) = receiving_file("notes.txt", b"plain text", Err("never asked"));
        assert!(
            refused(&answer).contains("PNG, JPEG, GIF or WebP"),
            "{answer:?}"
        );
        assert_eq!(unread, 0);

        let huge = png(8_000, 6_000);
        let (answer, _) = receiving_file("huge.png", &huge, Ok(()));
        assert!(refused(&answer).contains("8000"), "{answer:?}");

        // A PNG's signature before a header that states no size.
        let (answer, _) = receiving_file("cut.png", b"\x89PNG\r\n\x1a\n", Ok(()));
        assert!(
            matches!(answer, Ok(SessionFileResult::Refused { .. })),
            "{answer:?}"
        );
    }

    /// A frame that is not a file, or bytes that are not base64, are refused
    /// before the side is asked.
    #[test]
    fn an_unreadable_older_file_is_refused_before_the_side_is_asked() {
        let mut sent = Vec::new();
        session_file::write_file(
            &mut sent,
            &session_file::SessionFile {
                file_name: "pasted.png".into(),
                data_b64: "not base64!".into(),
            },
        )
        .unwrap();
        let answer = receive_file(&mut sent.as_slice(), || Err::<(), _>("never asked"), saved);
        assert_eq!(
            answer,
            Ok(SessionFileResult::refused(
                "The pasted file could not be read"
            ))
        );

        let answer = receive_file(
            &mut b"\0\0\0\x02{}".as_slice(),
            || Err::<(), _>("never asked"),
            saved,
        );
        assert!(!refused(&answer).is_empty(), "{answer:?}");
    }

    #[test]
    fn an_admitted_picture_is_read_whole_and_saved_by_its_detected_type() {
        let picture = png(640, 480);
        let (answer, unread) = receiving(&header("image/png", &picture), &picture, Ok(()));
        assert_eq!(
            answer,
            Ok(SessionFileResult::Saved {
                path: format!("png:{}", picture.len())
            })
        );
        assert_eq!(unread, 0);
    }

    /// The side's refusal is its own, and the picture is read off first.
    #[test]
    fn a_refused_paste_reads_the_picture_off() {
        let picture = jpeg(1024, 768);
        let (answer, unread) =
            receiving(&header("image/jpeg", &picture), &picture, Err("not yours"));
        assert_eq!(answer, Err("not yours"));
        assert_eq!(unread, 0);

        // A type no client sends is refused before the side is asked.
        let (answer, unread) = receiving(
            &header("image/heic", &picture),
            &picture,
            Err("never asked"),
        );
        assert!(refused(&answer).contains("PNG, JPEG, GIF or WebP"));
        assert_eq!(unread, 0);
    }

    /// Past its bounds, a header is refused before the side is asked, and
    /// nothing after it is read.
    #[test]
    fn a_header_past_its_bounds_is_refused_before_anything_is_read() {
        let picture = png(64, 64);
        for image in [
            PromptImageHeader {
                media_type: "image/png".into(),
                bytes: MAX_PROMPT_IMAGE_BYTES + 1,
            },
            PromptImageHeader {
                media_type: "i".repeat(MAX_MEDIA_TYPE_BYTES + 1),
                bytes: picture.len() as u64,
            },
            PromptImageHeader {
                media_type: "image/png".into(),
                bytes: 0,
            },
        ] {
            let (answer, unread) = receiving(&image, &picture, Err("never asked"));
            refused(&answer);
            assert_eq!(unread, framed(&picture).len());
        }
    }

    /// The picture is checked by its bytes: its header's type, and a size in
    /// pixels within the limit.
    #[test]
    fn a_picture_that_is_not_what_its_header_says_is_refused() {
        let shot = jpeg(640, 480);
        let (answer, _) = receiving(&header("image/png", &shot), &shot, Ok(()));
        assert!(refused(&answer).contains("not the type or length"));

        let huge = png(8000, 6000);
        let (answer, _) = receiving(&header("image/png", &huge), &huge, Ok(()));
        assert!(refused(&answer).contains("megapixels"));
    }

    #[test]
    fn a_route_error_says_whether_the_session_changed() {
        for changed in [
            "session_file_session_changed",
            "session_file_process_changed: pid 4",
            "session_file_ssh_changed",
        ] {
            assert_eq!(NotRouted::from_route_error(changed), NotRouted::Changed);
        }
        assert_eq!(
            NotRouted::from_route_error("session_file_ssh_upload_failed: stderr\nmore"),
            NotRouted::Failed("session_file_ssh_upload_failed".into())
        );
    }

    /// The paste folders of this test process: each name holds its maker's
    /// process id. Another process that once had this id may have left some,
    /// so a test compares them before and after.
    fn own_paste_folders() -> Vec<std::path::PathBuf> {
        let own = format!(
            "{}{}-",
            dure_private_files::PASTE_FOLDER_PREFIX,
            std::process::id()
        );
        let mut folders: Vec<_> = std::fs::read_dir(paste_root())
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&own))
            .map(|entry| entry.path())
            .collect();
        folders.sort();
        folders
    }

    /// One test, since both make paste folders and compare them: a picture
    /// the route took is kept privately under the name its type gives, at
    /// the path the route answered; one it did not take goes.
    #[test]
    fn a_saved_picture_stays_only_when_the_route_takes_it() {
        let before = own_paste_folders();
        let picture = png(64, 64);
        let refused = save_and_route(PromptImageType::Png, &picture, |_| {
            Err("session_file_session_changed".into())
        });
        assert!(matches!(
            refused,
            SessionFileResult::Refused { ref detail, .. } if detail.contains("changed")
        ));
        assert_eq!(own_paste_folders(), before);

        let mut given = Vec::new();
        let answer = save_and_route(PromptImageType::Png, &picture, |paths| {
            given.clone_from(&paths);
            Ok(vec!["/remote/hmux-paste/0-pasted-image.png".into()])
        });
        assert_eq!(
            answer,
            SessionFileResult::Saved {
                path: "/remote/hmux-paste/0-pasted-image.png".into()
            }
        );
        let saved = std::path::Path::new(&given[0]);
        assert_eq!(saved.file_name().unwrap(), "0-pasted-image.png");
        assert_eq!(std::fs::read(saved).unwrap(), picture);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &std::path::Path| {
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777
            };
            assert_eq!(mode(saved.parent().unwrap()), 0o700);
            assert_eq!(mode(saved), 0o600);
        }
        std::fs::remove_file(saved).unwrap();
        std::fs::remove_dir(saved.parent().unwrap()).unwrap();
        assert_eq!(own_paste_folders(), before);
    }
}
