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
//! The headers first: a prompt whose headers break the bounds is refused at
//! once. Then each picture as it arrives, one frame at a time, so at most one
//! picture is held in memory (`dure_hub_protocol::prompt_image`). The words
//! and the session are checked last, by the prompt itself
//! (`conversation::answer_prompt`). Any refusal after the bounds reads the
//! rest of the pictures off first, so the phone hears why.
//!
//! What the phone sent wrong is refused `invalid_request`; what this computer
//! could not do (no folder to save in, a full disk) `unavailable`, which a
//! phone may ask again.

use super::conversation::{self, BoxRoute, ConversationSink, PromptRequest, Refusal};
use dure_hub_protocol::conversation::{
    AgentPromptState, ConversationRefusal, HubAgentPromptResult,
};
use dure_hub_protocol::prompt_image::{self, PromptImageError, PromptImageHeader};
use dure_private_files::PrivateFiles;
use std::io::Read;
use std::path::Path;

/// What a prompt's pictures directory is named from.
const DIRECTORY_PREFIX: &str = "phone-";

/// Read the pictures `headers` announce from `stream`, save them under
/// `attachments`, and send `request` with them. Answers as
/// [`conversation::answer_prompt`] does.
pub(crate) fn answer(
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    attachments: Option<&Path>,
    request: PromptRequest,
    headers: &[PromptImageHeader],
    stream: &mut impl Read,
) -> HubAgentPromptResult {
    let pictures = match receive(stream, headers, attachments) {
        Ok(pictures) => pictures,
        Err((code, detail)) => return HubAgentPromptResult::refused(code, detail),
    };
    let paths = pictures
        .paths()
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let result = conversation::answer_prompt(
        sink,
        route,
        PromptRequest {
            attachments: paths,
            ..request
        },
    );
    match result.state {
        AgentPromptState::WrittenToPty | AgentPromptState::Unknown => {
            let _ = pictures.keep();
        }
        AgentPromptState::Refused => pictures.discard(),
    }
    result
}

/// The phone's request is unusable: it sent what it should not have.
fn invalid(detail: impl ToString) -> Refusal {
    (ConversationRefusal::InvalidRequest, detail.to_string())
}

/// This computer could not keep the pictures: asking again may work.
fn unavailable(detail: impl ToString) -> Refusal {
    (ConversationRefusal::Unavailable, detail.to_string())
}

/// Read and save every picture, or none.
///
/// Headers past the bounds are refused before anything is read: no phone
/// sends them. Any other refusal reads the rest of the pictures off first,
/// so a phone still sending hears it. A frame that cannot be read ends the
/// reading.
fn receive(
    stream: &mut impl Read,
    headers: &[PromptImageHeader],
    attachments: Option<&Path>,
) -> Result<PrivateFiles, Refusal> {
    prompt_image::check_bounds(headers).map_err(invalid)?;
    let ready = prompt_image::check_types(headers)
        .map_err(invalid)
        .and_then(|kinds| {
            let root =
                attachments.ok_or_else(|| unavailable("This desktop cannot receive pictures"))?;
            let pictures = PrivateFiles::create(root, DIRECTORY_PREFIX).map_err(unavailable)?;
            Ok((kinds, pictures))
        });
    let (kinds, mut pictures) = match ready {
        Ok(ready) => ready,
        Err(refusal) => {
            skip(stream, headers);
            return Err(refusal);
        }
    };
    for (index, (header, kind)) in headers.iter().zip(kinds).enumerate() {
        let refusal = match prompt_image::read_image(stream, header, kind) {
            Ok(bytes) => match pictures.add(&format!("image.{}", kind.extension()), &bytes) {
                Ok(_) => continue,
                Err(detail) => unavailable(detail),
            },
            Err(error @ PromptImageError::Frame(_)) => {
                pictures.discard();
                return Err(invalid(error));
            }
            Err(error) => invalid(error),
        };
        pictures.discard();
        skip(stream, &headers[index + 1..]);
        return Err(refusal);
    }
    Ok(pictures)
}

/// Read past the pictures `headers` announce, as far as they can be read.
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
        ApprovalAnswerRequest, ImageRequest, Refusal, SessionRequest, TranscriptRequest,
    };
    use crate::test_hub::{BOX_ID, TestHub};
    use crate::watch::Changes;
    use dure_hub_protocol::background_work::HubAgentBackgroundWorkResult;
    use dure_hub_protocol::conversation::{
        HubConversationImageResult, HubConversationTranscriptResult, read_prompt,
    };
    use dure_hub_protocol::hello::HubRequest;
    use dure_hub_protocol::prompt_image::{MAX_PROMPT_IMAGES, write_image};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR-png";
    const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, b'j', b'p', b'e', b'g'];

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
        fn prompt(&self, request: PromptRequest) -> HubAgentPromptResult {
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
        fn approval_answer(&self, _: ApprovalAnswerRequest) -> HubAgentPromptResult {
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
        let result = answer(Some(desk), route, root, request(text), headers, &mut stream);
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
            &[header("image/png", PNG), header("image/jpeg", JPEG)],
            &[PNG, JPEG],
        );
        assert_eq!(result.state, AgentPromptState::WrittenToPty);

        let prompts = desk.prompts.lock().unwrap();
        let (asked, bytes) = &prompts[0];
        assert_eq!(asked.text, "Why does this fail?");
        assert_eq!(bytes, &[PNG.to_vec(), JPEG.to_vec()]);
        // Named by place and detected type, in a new directory of their own.
        let names: Vec<_> = asked
            .attachments
            .iter()
            .map(|path| Path::new(path).file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["0-image.png", "1-image.jpg"]);
        let directory = Path::new(&asked.attachments[0]).parent().unwrap();
        assert_eq!(directory.parent().unwrap(), root);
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
            &[header("image/png", PNG)],
            &[PNG],
        );
        assert_eq!(result.code, Some(ConversationRefusal::NotIdle));
        assert_eq!(desk.prompts.lock().unwrap().len(), 1);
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
            &[header("image/png", PNG)],
            &[PNG],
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
            &[header("image/jpeg", JPEG)],
            &[JPEG],
        );
        assert_eq!(result.state, AgentPromptState::WrittenToPty);
        assert_eq!(desk.prompts.lock().unwrap()[0].0.text, "");
    }

    /// Words the desktop would refuse alone are refused beside pictures too,
    /// and the pictures go with them.
    #[test]
    fn unusable_words_take_the_pictures_with_them() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let result = send(
            &desk,
            home.path(),
            BoxRoute::Local,
            "clear \u{1b}[2J",
            &[header("image/png", PNG)],
            &[PNG],
        );
        assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        assert!(desk.prompts.lock().unwrap().is_empty());
        assert!(left(home.path()).is_empty());
    }

    #[test]
    fn a_picture_that_is_not_what_its_header_said_leaves_nothing() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        // The first announces a PNG and is a JPEG; then a shell script.
        for (headers, pictures) in [
            (
                vec![header("image/png", JPEG), header("image/png", PNG)],
                vec![JPEG, PNG],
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
            &[header("image/avif", PNG), header("image/png", PNG)],
            &[PNG, PNG],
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
            &[header("image/png", PNG)],
            &[PNG],
        );
        assert_eq!(result.code, Some(ConversationRefusal::Unavailable));
        assert_eq!(unread, 0);
        assert!(desk.prompts.lock().unwrap().is_empty());
    }

    /// A phone that stops sending halfway takes its pictures with it.
    #[test]
    fn a_phone_that_breaks_off_leaves_nothing() {
        let home = tempfile::tempdir().unwrap();
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        let result = send(
            &desk,
            home.path(),
            BoxRoute::Local,
            "Look",
            &[header("image/png", PNG), header("image/jpeg", JPEG)],
            &[PNG],
        );
        assert_eq!(result.code, Some(ConversationRefusal::InvalidRequest));
        assert!(left(home.path()).is_empty());
    }

    /// Nothing is read or created for headers past the bounds: no phone
    /// sends them.
    #[test]
    fn headers_past_the_bounds_are_refused_before_a_picture_is_read() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("chat-attachments");
        let desk = Desk::answering(HubAgentPromptResult::written("terminal-1", "7"));
        for headers in [
            vec![header("image/png", PNG); MAX_PROMPT_IMAGES + 1],
            vec![header("image/png", b"")],
            Vec::new(),
        ] {
            let result = answer(
                Some(&desk),
                BoxRoute::Local,
                Some(&root),
                request("Look"),
                &headers,
                &mut [].as_slice(),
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
            &[header("image/png", PNG)],
            &[PNG],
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
            let result = send(
                &desk,
                home.path(),
                route,
                "Look",
                &[header("image/png", PNG)],
                &[PNG],
            );
            assert_eq!(result.state, AgentPromptState::Refused);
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
            images: vec![header("image/jpeg", JPEG)],
        });
        write_image(&mut phone, JPEG).unwrap();
        let result = read_prompt(&mut phone).unwrap();
        assert_eq!(result.state, AgentPromptState::WrittenToPty);

        let prompts = desk.prompts.lock().unwrap();
        assert_eq!(prompts[0].0.text, "Look");
        assert_eq!(
            prompts[0].0.expected_conversation_id.as_deref(),
            Some("conversation-1")
        );
        assert_eq!(prompts[0].1, [JPEG.to_vec()]);
        assert!(Path::new(&prompts[0].0.attachments[0]).starts_with(&root));
    }
}
