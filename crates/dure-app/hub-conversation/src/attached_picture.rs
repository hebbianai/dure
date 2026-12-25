//! One picture a person attached to a message as a file, read for a phone's
//! chat (`ConversationAttachmentV1` on a computer, the gateway's
//! per-record request on a server, #1749). The desktop hub and the Hmux
//! mobile gateway read it the same way: by descriptor from the chat
//! attachments, without following a link anywhere on the way, only a plain
//! file this account owns ([`dure_private_files::open_owned_file_under`]),
//! its type from its bytes and its pixel count from its header, before
//! anything decodes it.

use dure_hub_protocol::conversation::{
    AttachedPictureAnswer, ConversationRefusal, HubConversationImageResult,
};
use dure_provider_transcript::hub;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a server's request reads one message's pictures attached as
/// files, so a slow disk cannot hold its exec open: the pictures it has not
/// reached by then are refused `probe_timeout`, which a phone asks again.
pub const ATTACHED_PICTURES_BUDGET: Duration = Duration::from_secs(20);

/// The pictures the person's message `words` attached as files below
/// `root`, the chat attachments, each by its reference line, as a server's
/// per-record request answers them: the ones an entry names, in line order,
/// each handed to `each` as soon as it is read, so a server sends it at
/// once. Together within `max_bytes` decoded, past which one answers
/// `unavailable`, as one that cannot be read does; one not reached within
/// `budget` is refused `probe_timeout`. Returns how many were handed on.
///
/// # Errors
/// What `each` returns, which stops the reading.
pub fn each_attached_picture<E>(
    words: &str,
    root: &Path,
    budget: Duration,
    max_bytes: u64,
    mut each: impl FnMut(AttachedPictureAnswer) -> Result<(), E>,
) -> Result<usize, E> {
    let started = Instant::now();
    let mut total = 0u64;
    let pictures = hub::attached_pictures(words, root);
    let count = pictures.len();
    for (index, relative) in pictures {
        let answer = if started.elapsed() >= budget {
            HubConversationImageResult::refused(
                ConversationRefusal::ProbeTimeout,
                "This picture took the server too long to read; ask again",
            )
        } else {
            let picture = read_attached_picture(root, &relative).filter(|(_, data)| {
                let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
                let decoded = u64::try_from(data.len() / 4 * 3 - padding).unwrap_or(u64::MAX);
                let within = total.saturating_add(decoded) <= max_bytes;
                if within {
                    total += decoded;
                }
                within
            });
            match picture {
                Some((media_type, data)) => HubConversationImageResult::image(media_type, data),
                None => HubConversationImageResult::unavailable(),
            }
        };
        each(AttachedPictureAnswer {
            index: Some(index),
            answer,
        })?;
    }
    Ok(count)
}

/// [`each_attached_picture`], all at once.
#[must_use]
pub fn attached_pictures_answer(
    words: &str,
    root: &Path,
    budget: Duration,
    max_bytes: u64,
) -> Vec<AttachedPictureAnswer> {
    let mut answers = Vec::new();
    let _ = each_attached_picture(words, root, budget, max_bytes, |answer| {
        answers.push(answer);
        Ok::<(), std::convert::Infallible>(())
    });
    answers
}

/// A picture to show: its media type and its bytes in base64.
pub type Picture = (&'static str, String);

/// The picture at `relative` below `root`, the chat attachments, or `None`:
/// a link on the way, no plain file of this account's, more than an image
/// answer carries, no picture type by its bytes, or more pixels than a
/// prompt's picture may have.
#[cfg(unix)]
#[must_use]
pub fn read_attached_picture(root: &Path, relative: &Path) -> Option<Picture> {
    use base64::Engine as _;
    use dure_hub_protocol::conversation::MAX_CONVERSATION_IMAGE_BYTES;
    use dure_hub_protocol::prompt_image::{MAX_PROMPT_IMAGE_PIXELS, PromptImageType};
    use std::io::Read;

    let file = dure_private_files::open_owned_file_under(root, relative).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_CONVERSATION_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > MAX_CONVERSATION_IMAGE_BYTES {
        return None;
    }
    let kind = PromptImageType::sniff(&bytes)?;
    let (width, height) = kind.dimensions(&bytes)?;
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MAX_PROMPT_IMAGE_PIXELS {
        return None;
    }
    Some((
        kind.media_type(),
        base64::engine::general_purpose::STANDARD.encode(&bytes),
    ))
}

/// Only Unix opens a file by descriptor this way; elsewhere no attached
/// picture is read, and none is named (`LocalConversations`).
#[cfg(not(unix))]
#[must_use]
pub fn read_attached_picture(_root: &Path, _relative: &Path) -> Option<Picture> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use dure_hub_protocol::conversation::ImageOutcome;
    use dure_hub_protocol::prompt_image::test_pictures;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn folder() -> (tempfile::TempDir, std::path::PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("chat-attachments");
        fs::create_dir_all(root.join("phone-1")).unwrap();
        (base, root)
    }

    /// A message attaching `names` below `root/phone-1`, a line each in the
    /// order given, as a conversation from before #3634 holds them.
    fn words(root: &Path, names: &[&str]) -> String {
        let paths: Vec<String> = names
            .iter()
            .map(|name| root.join("phone-1").join(name).display().to_string())
            .collect();
        let lines = dure_provider_transcript::prompt_attachments::earlier_reference_lines(&paths);
        format!("Look\n\n{lines}")
    }

    fn outcomes(answers: &[AttachedPictureAnswer]) -> Vec<(Option<u32>, ImageOutcome)> {
        answers
            .iter()
            .map(|answer| (answer.index, answer.answer.outcome))
            .collect()
    }

    #[test]
    fn answers_a_messages_pictures_by_their_lines() {
        let (_base, root) = folder();
        fs::write(root.join("phone-1/0.png"), test_pictures::png(4, 4)).unwrap();
        fs::write(root.join("phone-1/2.gif"), test_pictures::gif(4, 4)).unwrap();
        let message = words(&root, &["0.png", "1-notes.txt", "2.gif", "3-missing.png"]);
        let answers = attached_pictures_answer(&message, &root, ATTACHED_PICTURES_BUDGET, u64::MAX);
        assert_eq!(
            outcomes(&answers),
            [
                (Some(0), ImageOutcome::Image),
                (Some(2), ImageOutcome::Image),
                (Some(3), ImageOutcome::Unavailable),
            ]
        );
        assert_eq!(answers[1].answer.media_type.as_deref(), Some("image/gif"));
        // As the writer puts them, the pictures' lines stand first: the one
        // attached after the notes is answered at the second line.
        let paths = ["0.png", "1-notes.txt", "2.gif"]
            .map(|name| root.join("phone-1").join(name).display().to_string());
        let written =
            dure_provider_transcript::prompt_attachments::prompt_with_attachments("Look", &paths);
        let answers = attached_pictures_answer(&written, &root, ATTACHED_PICTURES_BUDGET, u64::MAX);
        assert_eq!(
            outcomes(&answers),
            [
                (Some(0), ImageOutcome::Image),
                (Some(1), ImageOutcome::Image)
            ]
        );
        assert_eq!(answers[1].answer.media_type.as_deref(), Some("image/gif"));
    }

    #[test]
    fn answers_unavailable_past_the_bytes_or_the_time_it_may_take() {
        let (_base, root) = folder();
        for name in ["0.png", "1.png"] {
            fs::write(root.join("phone-1").join(name), test_pictures::png(4, 4)).unwrap();
        }
        let message = words(&root, &["0.png", "1.png"]);
        let one = u64::try_from(test_pictures::png(4, 4).len()).unwrap();
        let answers = attached_pictures_answer(&message, &root, ATTACHED_PICTURES_BUDGET, one);
        assert_eq!(
            outcomes(&answers),
            [
                (Some(0), ImageOutcome::Image),
                (Some(1), ImageOutcome::Unavailable)
            ]
        );
        // Past the time it may take: refused, so a phone asks again.
        let late = attached_pictures_answer(&message, &root, Duration::ZERO, u64::MAX);
        assert_eq!(
            outcomes(&late),
            [
                (Some(0), ImageOutcome::Refused),
                (Some(1), ImageOutcome::Refused)
            ]
        );
        assert_eq!(late[0].answer.code, Some(ConversationRefusal::ProbeTimeout));
    }

    #[test]
    fn reads_a_picture_by_the_type_its_bytes_show() {
        let (_base, root) = folder();
        // A name that says JPEG over PNG bytes: the bytes decide.
        fs::write(
            root.join("phone-1/0-image.jpg"),
            test_pictures::png(640, 480),
        )
        .unwrap();
        let (media_type, data) =
            read_attached_picture(&root, Path::new("phone-1/0-image.jpg")).expect("a picture");
        assert_eq!(media_type, "image/png");
        assert!(!data.is_empty());
    }

    #[test]
    fn reads_nothing_that_is_no_picture_or_past_its_limits() {
        let (_base, root) = folder();
        fs::write(root.join("phone-1/notes.png"), b"just words").unwrap();
        // The header claims more than 40 million pixels: refused unread.
        fs::write(
            root.join("phone-1/bomb.png"),
            test_pictures::png(10_000, 4_001),
        )
        .unwrap();
        let mut over = test_pictures::png(16, 16);
        over.resize(
            usize::try_from(dure_hub_protocol::conversation::MAX_CONVERSATION_IMAGE_BYTES).unwrap()
                + 1,
            0,
        );
        fs::write(root.join("phone-1/large.png"), over).unwrap();
        fs::write(root.join("phone-1/empty.png"), test_pictures::png(0, 10)).unwrap();
        for name in [
            "notes.png",
            "bomb.png",
            "large.png",
            "empty.png",
            "missing.png",
        ] {
            assert_eq!(
                read_attached_picture(&root, &Path::new("phone-1").join(name)),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn reads_nothing_through_a_link_swapped_in_mid_path() {
        let (base, root) = folder();
        let elsewhere = base.path().join("elsewhere");
        fs::create_dir_all(elsewhere.join("inner")).unwrap();
        fs::write(
            elsewhere.join("inner/0-image.png"),
            test_pictures::png(8, 8),
        )
        .unwrap();
        symlink(&elsewhere, root.join("phone-2")).unwrap();
        assert_eq!(
            read_attached_picture(&root, Path::new("phone-2/inner/0-image.png")),
            None
        );
        // Nor through one that stays inside the folder.
        fs::write(root.join("phone-1/0-image.png"), test_pictures::png(8, 8)).unwrap();
        symlink("phone-1", root.join("phone-3")).unwrap();
        assert!(read_attached_picture(&root, Path::new("phone-1/0-image.png")).is_some());
        assert_eq!(
            read_attached_picture(&root, Path::new("phone-3/0-image.png")),
            None
        );
    }
}
