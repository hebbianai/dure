//! The pictures a phone attaches to a prompt (#1749), from the frames after
//! the greeting to the prompt that names them.
//!
//! # Where they land
//!
//! In the app's chat attachments (`<app root>/chat-attachments/`), where the
//! desktop's composer keeps the files a person attaches to a local terminal
//! agent's message (`native-…`). Each prompt's pictures get a new private
//! directory, `phone-…`, from the shared writer (`dure_private_files`):
//! `0700`, each picture `0600`, named by its place in the prompt and the type
//! its bytes show (`0-image.jpg`), never by anything the phone wrote. The
//! desktop's conversation then shows them as it shows its own, and the agent
//! reads them by path, as it reads a paste into the desktop's composer.
//!
//! # How long they stay
//!
//! A prompt that was not written takes its pictures with it at once: a
//! refusal, a phone that broke off, a picture that was not what its header
//! said. A prompt that was written, or may have been (`unknown`), keeps them
//! for the conversation that names them, as the desktop composer's are kept
//! (#1209 decides when such folders go). A phone that tries again sends the
//! pictures again; the refused attempt left nothing behind.
//!
//! # What is checked, and when
//!
//! The headers' bounds first: a prompt whose headers break them is refused
//! at once, and nothing after them is read. Then everything decided without
//! the pictures, before one is read or saved: whose session it is, its
//! names, its words (`conversation::checked_prompt`), the pictures' types,
//! a place to save them and room on its disk (`dure_private_files::FREE_SPACE_FLOOR`). Then
//! each picture as it arrives, one frame at a time, so at most one picture
//! is held in memory (`dure_hub_protocol::prompt_image`). A refusal reads the
//! rest of the pictures off first, without keeping them, so the phone hears
//! why; one whose frames cannot be followed any more ends the exchange.
//!
//! What the phone sent wrong is refused `invalid_request`. What this computer
//! could not do (no folder to save in, a full disk) and a phone link that
//! stopped are `unavailable`, which a phone may ask again.

use super::conversation::{self, BoxRoute, ConversationSink, PromptRequest};
use super::permission::{self, PhonePermission};
use super::session_file::{PasteBudget, retry_after};
use dure_hub_protocol::conversation::{
    AgentPromptState, ConversationRefusal, HubAgentPromptResult,
};
use dure_hub_protocol::prompt_image::{
    self, MAX_PROMPT_IMAGE_BYTES, MAX_PROMPT_IMAGES, PromptImageHeader,
};
use dure_private_files::{PrivateFiles, free_space, leaves_the_floor};
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

const DIRECTORY_PREFIX: &str = "phone-";

/// The most a prompt's pictures can be. It fits what the writer saves for one
/// message and what the router carries for one paste, so a prompt within the
/// protocol's limits is never cut short by either.
const MOST_PICTURE_BYTES: u64 = MAX_PROMPT_IMAGES as u64 * MAX_PROMPT_IMAGE_BYTES;
const _: () = {
    assert!(MAX_PROMPT_IMAGES <= dure_private_files::MAX_FILES);
    assert!(MOST_PICTURE_BYTES <= dure_private_files::MAX_BYTES as u64);
    assert!(MAX_PROMPT_IMAGES <= hmux_client::session_files::MAX_FILES);
    assert!(MOST_PICTURE_BYTES <= hmux_client::session_files::MAX_BYTES);
};

/// Answer an `AgentPromptV2`: check the device's budget, read its pictures off
/// `stream`, save them, and prompt with them, or refuse.
#[allow(clippy::too_many_arguments)]
pub(crate) fn answer(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    attachments: Option<&Path>,
    budget: &PasteBudget,
    device: &str,
    request: PromptRequest,
    headers: &[PromptImageHeader],
    stream: &mut impl Read,
    permission: &PhonePermission,
) -> HubAgentPromptResult {
    answer_at(
        sink,
        route,
        attachments,
        budget,
        device,
        Instant::now(),
        request,
        headers,
        stream,
        permission,
    )
}

#[allow(clippy::too_many_arguments)]
fn answer_at(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    attachments: Option<&Path>,
    budget: &PasteBudget,
    device: &str,
    now: Instant,
    request: PromptRequest,
    headers: &[PromptImageHeader],
    stream: &mut impl Read,
    permission: &PhonePermission,
) -> HubAgentPromptResult {
    if let Err(error) = prompt_image::check_bounds(headers) {
        return refused(ConversationRefusal::InvalidRequest, error);
    }
    let ready =
        conversation::checked_prompt(sink, route, request, true).and_then(|(sink, request)| {
            let kinds = prompt_image::check_types(headers)
                .map_err(|error| refused(ConversationRefusal::InvalidRequest, error))?;
            let charge = Charge::take(budget, device, now).map_err(rate_limited)?;
            let announced = headers.iter().map(|header| header.bytes).sum();
            let pictures = saving(attachments, announced, attachments.and_then(free_space))?;
            Ok((sink, request, kinds, charge, pictures))
        });
    let (sink, request, kinds, charge, mut pictures) = match ready {
        Ok(ready) => ready,
        Err(refusal) => {
            skip(stream, headers);
            return refusal;
        }
    };
    // An early return drops `pictures` unkept, which removes them, and
    // `charge` unkept, which gives it back.
    for (index, (header, kind)) in headers.iter().zip(kinds).enumerate() {
        let refusal = match prompt_image::read_image(stream, header, kind) {
            Ok(_) if permission.to_write().is_err() => {
                return refused(ConversationRefusal::Unavailable, permission::ENDED);
            }
            Ok(bytes) => match pictures.add(&format!("image.{}", kind.extension()), &bytes) {
                Ok(_) => continue,
                Err(detail) => refused(ConversationRefusal::Unavailable, detail),
            },
            Err(error) if error.is_link() => {
                return refused(ConversationRefusal::Unavailable, error);
            }
            Err(error) if error.leaves_the_stream_in_step() => {
                refused(ConversationRefusal::InvalidRequest, error)
            }
            Err(error) => return refused(ConversationRefusal::InvalidRequest, error),
        };
        skip(stream, &headers[index + 1..]);
        return refusal;
    }
    let paths = pictures
        .paths()
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let request = PromptRequest {
        attachments: paths,
        ..request
    };
    let result = sink.prompt(
        request,
        permission,
        crate::conversation::PromptSource::Composer,
    );
    if matches!(
        result.state,
        AgentPromptState::WrittenToPty | AgentPromptState::Unknown
    ) {
        let _ = pictures.keep();
        charge.keep();
    }
    result
}

/// What one prompt with pictures took from its device's budget. It goes back
/// unless the agent got the prompt, or may have: the phone sends a prompt
/// again by itself while the agent takes none ("not now"), and those tries
/// must not use up what the person may send.
struct Charge<'a> {
    budget: &'a PasteBudget,
    device: &'a str,
    at: Instant,
    kept: bool,
}

impl<'a> Charge<'a> {
    fn take(budget: &'a PasteBudget, device: &'a str, at: Instant) -> Result<Self, Duration> {
        budget.take(device, at)?;
        Ok(Self {
            budget,
            device,
            at,
            kept: false,
        })
    }

    fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Charge<'_> {
    fn drop(&mut self) {
        if !self.kept {
            self.budget.refund(self.device, self.at);
        }
    }
}

fn refused(code: ConversationRefusal, detail: impl ToString) -> HubAgentPromptResult {
    HubAgentPromptResult::refused(code, detail.to_string())
}

fn rate_limited(wait: Duration) -> HubAgentPromptResult {
    let when = retry_after(wait);
    HubAgentPromptResult::rate_limited(
        wait,
        format!(
            "This phone has attached as many pictures as this computer takes for now. Try again in {when}"
        ),
    )
}

/// A new private folder for a prompt's pictures, `announced` bytes in all,
/// if this computer has a place to save them and room past the disk's floor.
/// The session route is checked before the prompt is written.
fn saving(
    attachments: Option<&Path>,
    announced: u64,
    free: Option<u64>,
) -> Result<PrivateFiles, HubAgentPromptResult> {
    let root = attachments.ok_or_else(|| {
        refused(
            ConversationRefusal::Unavailable,
            "This computer cannot receive pictures",
        )
    })?;
    if !leaves_the_floor(announced, free) {
        return Err(refused(
            ConversationRefusal::Unavailable,
            "This computer is short of disk space for the pictures",
        ));
    }
    PrivateFiles::create(root, DIRECTORY_PREFIX)
        .map_err(|detail| refused(ConversationRefusal::Unavailable, detail))
}

/// Read past the pictures `headers` announce, without keeping them, so a
/// phone still sending hears the refusal. Stops at the first frame that
/// cannot be read past.
fn skip(stream: &mut impl Read, headers: &[PromptImageHeader]) {
    for header in headers {
        if prompt_image::skip_image(stream, header).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{
        ApprovalAnswerRequest, ImageRequest, QuestionAnswerRequest, Refusal, SessionRequest,
        TranscriptRequest,
    };
    use crate::test_hub::{BOX_ID, TestHub};
    use dure_hub_protocol::background_work::HubAgentBackgroundWorkResult;
    use dure_hub_protocol::conversation::{
        HubConversationImageResult, HubConversationTranscriptResult, read_prompt,
    };
    use dure_hub_protocol::hello::HubRequest;
    use dure_hub_protocol::prompt_image::test_pictures::{jpeg, png};
    use dure_hub_protocol::prompt_image::{MAX_MEDIA_TYPE_BYTES, MAX_PROMPT_IMAGES, write_image};
    use dure_hub_protocol::watch::Changes;
    use dure_private_files::FREE_SPACE_FLOOR;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::{Arc, LazyLock, Mutex};

    static PNG: LazyLock<Vec<u8>> = LazyLock::new(|| png(640, 480));
    static JPEG: LazyLock<Vec<u8>> = LazyLock::new(|| jpeg(1024, 768));

    fn png_shot() -> &'static [u8] {
        &PNG
    }

    fn jpeg_shot() -> &'static [u8] {
        &JPEG
    }

    /// A desktop that writes nothing: it records each prompt with the bytes
    /// of the pictures it names, as they were when it was asked, and answers
    /// as told.
    struct Desk {
        answer: HubAgentPromptResult,
        prompts: Mutex<Vec<(PromptRequest, Vec<Vec<u8>>)>>,
    }

    impl Desk {
        fn answering(answer: HubAgentPromptResult) -> Self {
            Self {
                answer,
                prompts: Mutex::default(),
            }
        }
    }

    impl ConversationSink for Desk {
        fn transcript(&self, _: TranscriptRequest) -> HubConversationTranscriptResult {
            unreachable!("only prompts here")
        }
        fn prompt(
            &self,
            request: PromptRequest,
            _: &crate::permission::PhonePermission,
            _: crate::conversation::PromptSource,
        ) -> HubAgentPromptResult {
            let bytes = request
                .attachments
                .iter()
                .map(|path| fs::read(path).unwrap())
                .collect();
            self.prompts.lock().unwrap().push((request, bytes));
            self.answer.clone()
        }
        fn background_work(&self, _: SessionRequest) -> HubAgentBackgroundWorkResult {
            unreachable!("only prompts here")
        }
        fn approval_answer(
            &self,
            _: ApprovalAnswerRequest,
            _: &crate::permission::PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!("only prompts here")
        }

        fn question_answer(
            &self,
            _: QuestionAnswerRequest,
            _: &crate::permission::PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!("only prompts here")
        }
        fn image(&self, _: ImageRequest) -> HubConversationImageResult {
            unreachable!("only prompts here")
        }
        fn watch(&self, _: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
            unreachable!("only prompts here")
        }
    }

    fn request(text: &str) -> PromptRequest {
        PromptRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            text: text.into(),
            expected_terminal_epoch: "terminal-1".into(),
            expected_conversation_id: None,
            keep_during_handover: false,
            attachments: Vec::new(),
        }
    }

    fn header(media_type: &str, bytes: &[u8]) -> PromptImageHeader {
        PromptImageHeader {
            media_type: media_type.into(),
            bytes: bytes.len() as u64,
        }
    }

    /// The frames a phone sends after the greeting.
    fn frames(pictures: &[&[u8]]) -> Vec<u8> {
        let mut stream = Vec::new();
        for picture in pictures {
            write_image(&mut stream, picture).unwrap();
        }
        stream
    }

    /// The directories under `root`.
    fn left(root: &Path) -> Vec<PathBuf> {
        fs::read_dir(root)
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default()
    }

    fn send(
        desk: &Desk,
        root: &Path,
        route: BoxRoute,
        text: &str,
        headers: &[PromptImageHeader],
        pictures: &[&[u8]],
    ) -> HubAgentPromptResult {
        let (result, _) = send_reading(desk, Some(root), route, text, headers, pictures);
        result
    }

    /// As [`send`], with how many of the bytes sent were left unread.
    fn send_reading(
        desk: &Desk,
        root: Option<&Path>,
        route: BoxRoute,
        text: &str,
        headers: &[PromptImageHeader],
        pictures: &[&[u8]],
    ) -> (HubAgentPromptResult, usize) {
        let sent = frames(pictures);
        let mut stream = sent.as_slice();
        let budget = PasteBudget::default();
        let result = answer(
            Some(desk),
            route,
            root,
            &budget,
            "phone-1",
            request(text),
            headers,
            &mut stream,
            &crate::permission::PhonePermission::always(),
        );
        (result, stream.len())
    }

    #[test]
    fn saves_each_picture_privately_and_names_it_in_the_prompt() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let result = send(
            &desk,
            &root,
            BoxRoute::Local,
            "Why does this fail?",
            &[
                header("image/png", png_shot()),
                header("image/jpeg", jpeg_shot()),
            ],
            &[png_shot(), jpeg_shot()],
        );
        assert_eq!(result.state, AgentPromptState::WrittenToPty);

        let prompts = desk.prompts.lock().unwrap();
        let (asked, bytes) = &prompts[0];
        assert_eq!(asked.text, "Why does this fail?");
        assert_eq!(bytes, &[png_shot().to_vec(), jpeg_shot().to_vec()]);
        // Named by place and detected type, in a new directory of their own.
        let names: Vec<_> = asked
            .attachments
            .iter()
            .map(|path| Path::new(path).file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["0-image.png", "1-image.jpg"]);
        let directory = Path::new(&asked.attachments[0]).parent().unwrap();
        assert_eq!(directory.parent().unwrap(), root);
        for path in std::iter::once(directory).chain(asked.attachments.iter().map(Path::new)) {
            assert!(dure_private_files::Entry::at(path).unwrap().owner_only());
        }
        assert!(
            directory
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("phone-")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(directory), 0o700);
            assert_eq!(mode(Path::new(&asked.attachments[1])), 0o600);
        }
        // Written: kept for the conversation that names them.
        assert!(Path::new(&asked.attachments[1]).is_file());
    }

    #[test]
    fn a_prompt_that_is_not_written_leaves_no_picture() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::refused(
            ConversationRefusal::NotIdle,
            "The agent is not waiting for input",
        ));
        let result = send(
            &desk,
            home.path(),
            BoxRoute::Local,
            "Look",
            &[header("image/png", png_shot())],
            &[png_shot()],
        );
        assert_eq!(result.code, Some(ConversationRefusal::NotIdle));
        assert_eq!(desk.prompts.lock().unwrap().len(), 1);
        assert!(left(home.path()).is_empty());
    }

    /// The pictures of a phone that was removed while it sent them are not saved, and
    /// nobody is asked to prompt with them.
    #[test]
    fn a_removed_phones_pictures_are_not_saved() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let budget = PasteBudget::default();
        let result = answer(
            Some(&desk),
            BoxRoute::Local,
            Some(home.path()),
            &budget,
            "phone-1",
            request("Look"),
            &[header("image/png", png_shot())],
            &mut frames(&[png_shot()]).as_slice(),
            &PhonePermission::given_while(|| false),
        );
        assert_eq!(result.detail.as_deref(), Some(permission::ENDED));
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(left(home.path()).is_empty());
    }

    /// It may have been written: the conversation may name the pictures.
    #[test]
    fn a_prompt_that_may_have_been_written_keeps_its_pictures() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::unknown("lost"));
        let result = send(
            &desk,
            home.path(),
            BoxRoute::Local,
            "Look",
            &[header("image/png", png_shot())],
            &[png_shot()],
        );
        assert_eq!(result.state, AgentPromptState::Unknown);
        assert_eq!(left(home.path()).len(), 1);
    }

    #[test]
    fn pictures_alone_need_no_words() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let result = send(
            &desk,
            home.path(),
            BoxRoute::Local,
            " \n",
            &[header("image/jpeg", jpeg_shot())],
            &[jpeg_shot()],
        );
        assert_eq!(result.state, AgentPromptState::WrittenToPty);
        assert_eq!(desk.prompts.lock().unwrap()[0].0.text, "");
    }

    /// Words the desktop would refuse alone are refused beside pictures too,
    /// and so are names no session has, before a picture is saved: the
    /// pictures are read off and dropped.
    #[test]
    fn unusable_words_or_names_are_refused_before_a_picture_is_saved() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let words = request("clear \u{1b}[2J");
        let epoch = PromptRequest {
            expected_terminal_epoch: String::new(),
            ..request("Look")
        };
        let conversation = PromptRequest {
            expected_conversation_id: Some("a\nb".into()),
            ..request("Look")
        };
        let session = PromptRequest {
            session_id: "x".repeat(257),
            ..request("Look")
        };
        for asked in [words, epoch, conversation, session] {
            let sent = frames(&[png_shot(), jpeg_shot()]);
            let mut stream = sent.as_slice();
            let budget = PasteBudget::default();
            let result = answer(
                Some(&desk),
                BoxRoute::Local,
                Some(&root),
                &budget,
                "phone-1",
                asked,
                &[
                    header("image/png", png_shot()),
                    header("image/jpeg", jpeg_shot()),
                ],
                &mut stream,
                &crate::permission::PhonePermission::always(),
            );
            assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
            assert!(stream.is_empty());
        }
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(!root.exists());
    }

    #[test]
    fn a_picture_that_is_not_what_its_header_said_leaves_nothing() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        // The first announces a png_shot() and is a jpeg_shot(); then a shell script.
        for (headers, pictures) in [
            (
                vec![
                    header("image/png", jpeg_shot()),
                    header("image/png", png_shot()),
                ],
                vec![jpeg_shot(), png_shot()],
            ),
            (
                vec![header("image/png", b"#!/bin/sh\n")],
                vec![b"#!/bin/sh\n".as_slice()],
            ),
        ] {
            let (result, unread) = send_reading(
                &desk,
                Some(home.path()),
                BoxRoute::Local,
                "Look",
                &headers,
                &pictures,
            );
            assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
            // The rest was read off, so the phone hears the refusal.
            assert_eq!(unread, 0);
        }
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(left(home.path()).is_empty());
    }

    /// A type a newer phone might send is refused with a reason it hears.
    #[test]
    fn a_type_this_computer_does_not_take_is_refused_once_read_off() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let (result, unread) = send_reading(
            &desk,
            Some(&root),
            BoxRoute::Local,
            "Look",
            &[
                header("image/avif", png_shot()),
                header("image/png", png_shot()),
            ],
            &[png_shot(), png_shot()],
        );
        assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        assert!(result.detail.unwrap().contains("image/avif"));
        assert_eq!(unread, 0);
        assert!(!root.exists());
    }

    /// The computer could not keep them: the phone may ask again.
    #[test]
    fn a_computer_that_cannot_save_says_so() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        fs::write(&root, b"not a folder").unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let (result, unread) = send_reading(
            &desk,
            Some(&root),
            BoxRoute::Local,
            "Look",
            &[header("image/png", png_shot())],
            &[png_shot()],
        );
        assert_eq!(result.code, Some(ConversationRefusal::Unavailable));
        assert_eq!(unread, 0);
        assert!(desk.prompts.lock().unwrap().is_empty());
    }

    /// A phone that stops sending halfway takes its pictures with it, and
    /// hears that its link, not its pictures, failed.
    #[test]
    fn a_phone_that_breaks_off_leaves_nothing() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let whole = frames(&[png_shot(), jpeg_shot()]);
        for sent in [
            &whole[..whole.len() - 1],
            &whole[..frames(&[png_shot()]).len()],
        ] {
            let budget = PasteBudget::default();
            let result = answer(
                Some(&desk),
                BoxRoute::Local,
                Some(home.path()),
                &budget,
                "phone-1",
                request("Look"),
                &[
                    header("image/png", png_shot()),
                    header("image/jpeg", jpeg_shot()),
                ],
                &mut &sent[..],
                &crate::permission::PhonePermission::always(),
            );
            assert_eq!(result.code, Some(ConversationRefusal::Unavailable));
            assert!(
                result
                    .detail
                    .unwrap()
                    .starts_with("The pictures could not be read")
            );
        }
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(left(home.path()).is_empty());
    }

    /// A frame longer than its header said cannot be read past: refused, and
    /// what was saved goes.
    #[test]
    fn a_picture_longer_than_announced_leaves_nothing() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let result = send(
            &desk,
            home.path(),
            BoxRoute::Local,
            "Look",
            &[
                header("image/png", png_shot()),
                header("image/jpeg", &jpeg_shot()[1..]),
            ],
            &[png_shot(), jpeg_shot()],
        );
        assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(left(home.path()).is_empty());
    }

    /// A picture far larger than its bytes suggest is refused before it is
    /// saved, and the rest are read off.
    #[test]
    fn a_picture_past_the_pixel_cap_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let huge = png(10_000, 10_000);
        let (result, unread) = send_reading(
            &desk,
            Some(home.path()),
            BoxRoute::Local,
            "Look",
            &[
                header("image/png", png_shot()),
                header("image/png", &huge),
                header("image/jpeg", jpeg_shot()),
            ],
            &[png_shot(), &huge, jpeg_shot()],
        );
        assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        assert!(result.detail.unwrap().contains("megapixels"));
        assert_eq!(unread, 0);
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(left(home.path()).is_empty());
    }

    /// A disk without room for the pictures past the floor is this
    /// computer's to fix: nothing is created.
    #[test]
    fn a_disk_short_of_room_refuses_before_saving() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let short = saving(Some(&root), 10, Some(FREE_SPACE_FLOOR + 9)).unwrap_err();
        assert_eq!(short.code, Some(ConversationRefusal::Unavailable));
        assert!(!root.exists());
        let room = saving(Some(&root), 10, Some(FREE_SPACE_FLOOR + 10)).unwrap();
        assert!(room.directory().starts_with(&root));
        drop(room);
        assert!(left(&root).is_empty());
        // Windows needs a measurement before it can accept the picture.
        assert_eq!(saving(Some(&root), 10, None).is_ok(), !cfg!(windows));
        assert!(left(&root).is_empty());
    }

    /// Nothing is read or created for headers past the bounds: no phone
    /// sends them.
    #[test]
    fn headers_past_the_bounds_are_refused_before_a_picture_is_read() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        for headers in [
            vec![header("image/png", png_shot()); MAX_PROMPT_IMAGES + 1],
            vec![header("image/png", b"")],
            vec![PromptImageHeader {
                media_type: "i".repeat(MAX_MEDIA_TYPE_BYTES + 1),
                bytes: 10,
            }],
            Vec::new(),
        ] {
            let budget = PasteBudget::default();
            let result = answer(
                Some(&desk),
                BoxRoute::Local,
                Some(&root),
                &budget,
                "phone-1",
                request("Look"),
                &headers,
                &mut [].as_slice(),
                &crate::permission::PhonePermission::always(),
            );
            assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        }
        assert!(!root.exists());
    }

    #[test]
    fn a_desktop_with_nowhere_to_save_refuses_pictures() {
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let (result, unread) = send_reading(
            &desk,
            None,
            BoxRoute::Local,
            "Look",
            &[header("image/png", png_shot())],
            &[png_shot()],
        );
        assert_eq!(result.code, Some(ConversationRefusal::Unavailable));
        assert_eq!(unread, 0);
        assert!(desk.prompts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_session_this_desktop_does_not_serve_never_gets_the_pictures() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        for route in [BoxRoute::Remote, BoxRoute::Unknown] {
            let (result, unread) = send_reading(
                &desk,
                Some(home.path()),
                route,
                "Look",
                &[header("image/png", png_shot())],
                &[png_shot()],
            );
            assert_eq!(result.state, AgentPromptState::Refused);
            assert_eq!(unread, 0);
        }
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(left(home.path()).is_empty());
    }

    /// The whole way: the greeting, the pictures after it, and the answer.
    #[test]
    fn a_phone_sends_pictures_after_the_greeting() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Arc::new(Desk::answering(HubAgentPromptResult::written(
            "terminal-1",
            "7",
        )));
        let served = Arc::clone(&desk);
        let hub = TestHub::start(|services| {
            services
                .serving_conversations(served)
                .saving_attachments_in(root.clone())
        });
        let mut phone = hub.ask(HubRequest::AgentPromptV2 {
            box_id: BOX_ID.into(),
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            text: "Look".into(),
            expected_terminal_epoch: "terminal-1".into(),
            expected_conversation_id: Some("conversation-1".into()),
            images: vec![header("image/jpeg", jpeg_shot())],
        });
        write_image(&mut phone, jpeg_shot()).unwrap();
        let result = read_prompt(&mut phone).unwrap();
        assert_eq!(result.state, AgentPromptState::WrittenToPty);

        let prompts = desk.prompts.lock().unwrap();
        assert_eq!(prompts[0].0.text, "Look");
        assert_eq!(
            prompts[0].0.expected_conversation_id.as_deref(),
            Some("conversation-1")
        );
        assert_eq!(prompts[0].1, [jpeg_shot().to_vec()]);
        assert!(Path::new(&prompts[0].0.attachments[0]).starts_with(&root));
    }

    /// A phone past its per-device budget is refused `rate_limited` with its
    /// picture frames drained and nothing saved; another device keeps its own
    /// budget, and refilling restores the first device.
    #[test]
    fn prompts_past_the_device_budget_are_refused_without_saving() {
        use crate::session_file::PASTE_PACE;

        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let budget = PasteBudget::default();
        let start = Instant::now();
        let ask = |device: &str, at: Instant, root: &Path| {
            let sent = frames(&[png_shot(), jpeg_shot()]);
            let mut stream = sent.as_slice();
            let result = answer_at(
                Some(&desk),
                BoxRoute::Local,
                Some(root),
                &budget,
                device,
                at,
                request("Look"),
                &[
                    header("image/png", png_shot()),
                    header("image/jpeg", jpeg_shot()),
                ],
                &mut stream,
                &crate::permission::PhonePermission::always(),
            );
            (result, stream.len())
        };

        for _ in 0..PASTE_PACE.burst {
            let (result, unread) = ask("phone-1", start, &root);
            assert_eq!(result.state, AgentPromptState::WrittenToPty);
            assert_eq!(unread, 0);
        }
        let saved_before = left(&root).len();
        assert_eq!(saved_before, PASTE_PACE.burst as usize);

        // Next prompt from the same phone is refused before saving, with its
        // picture frames drained so the phone hears the refusal.
        let over_root = home.path().join("over-budget");
        let (limited, unread) = ask("phone-1", start, &over_root);
        assert_eq!(limited.state, AgentPromptState::Refused);
        assert_eq!(limited.code, Some(ConversationRefusal::RateLimited));
        assert_eq!(
            limited.retry_after_ms,
            Some(PASTE_PACE.refill.as_millis() as u64)
        );
        assert!(
            limited
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("Try again"))
        );
        assert_eq!(unread, 0);
        assert!(!over_root.exists());
        assert_eq!(
            desk.prompts.lock().unwrap().len(),
            PASTE_PACE.burst as usize
        );

        // Another phone has its own budget.
        let (other, unread) = ask("phone-2", start, &root);
        assert_eq!(other.state, AgentPromptState::WrittenToPty);
        assert_eq!(unread, 0);

        // After one refill interval, phone-1 may attach pictures again.
        let (refilled, unread) = ask("phone-1", start + PASTE_PACE.refill, &root);
        assert_eq!(refilled.state, AgentPromptState::WrittenToPty);
        assert_eq!(unread, 0);
    }

    /// The phone sends a prompt again by itself while the agent takes none.
    /// Those tries leave nothing behind, so they use up nothing.
    #[test]
    fn a_prompt_the_agent_did_not_take_is_not_counted() {
        use crate::session_file::PASTE_PACE;

        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let busy = Desk::answering(HubAgentPromptResult::refused(
            ConversationRefusal::NotIdle,
            "The agent is working",
        ));
        let idle = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let budget = PasteBudget::default();
        let start = Instant::now();
        let ask_in = |desk: &Desk, root: Option<&Path>| {
            answer_at(
                Some(desk),
                BoxRoute::Local,
                root,
                &budget,
                "phone-1",
                start,
                request("Look"),
                &[header("image/png", png_shot())],
                &mut frames(&[png_shot()]).as_slice(),
                &crate::permission::PhonePermission::always(),
            )
            .code
        };
        let ask = |desk: &Desk| ask_in(desk, Some(&root));
        for _ in 0..PASTE_PACE.burst * 3 {
            assert_eq!(ask(&busy), Some(ConversationRefusal::NotIdle));
            // Nowhere to save them: refused before the agent was asked.
            assert_eq!(ask_in(&idle, None), Some(ConversationRefusal::Unavailable));
        }
        assert!(left(&root).is_empty());
        for _ in 0..PASTE_PACE.burst {
            assert_eq!(ask(&idle), None);
        }
        assert_eq!(ask(&idle), Some(ConversationRefusal::RateLimited));
    }

    /// End-to-end through the hub: a burst past the budget is refused with
    /// `rate_limited` over the wire and leaves nothing saved on disk.
    #[test]
    fn hub_refuses_prompt_pictures_past_the_device_budget() {
        use crate::session_file::PASTE_PACE;

        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Arc::new(Desk::answering(HubAgentPromptResult::written(
            "terminal-1",
            "7",
        )));
        let served = Arc::clone(&desk);
        let hub = TestHub::start(|services| {
            services
                .serving_conversations(served)
                .saving_attachments_in(root.clone())
        });
        let send_one = || {
            let mut phone = hub.ask(HubRequest::AgentPromptV2 {
                box_id: BOX_ID.into(),
                workspace_id: "workspace-1".into(),
                session_id: "session-1".into(),
                text: "Look".into(),
                expected_terminal_epoch: "terminal-1".into(),
                expected_conversation_id: Some("conversation-1".into()),
                images: vec![header("image/jpeg", jpeg_shot())],
            });
            write_image(&mut phone, jpeg_shot()).unwrap();
            read_prompt(&mut phone).unwrap()
        };
        for _ in 0..PASTE_PACE.burst {
            assert_eq!(send_one().state, AgentPromptState::WrittenToPty);
        }
        let refused = send_one();
        assert_eq!(refused.state, AgentPromptState::Refused);
        assert_eq!(refused.code, Some(ConversationRefusal::RateLimited));
        assert_eq!(left(&root).len(), PASTE_PACE.burst as usize);
        assert_eq!(
            desk.prompts.lock().unwrap().len(),
            PASTE_PACE.burst as usize
        );
    }
}
