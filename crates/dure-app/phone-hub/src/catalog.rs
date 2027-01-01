//! 인증을 통과한 폰에게 무엇을 말해 주는지.
//!
//! # 허용 목록이 요점이다
//!
//! `SessionDescriptor` 를 그대로 직렬화하지 않는다. 필드를 하나씩 옮겨 적는다 —
//! 매니페스트에 필드가 하나 늘어날 때 그것이 폰으로 조용히 새어 나가는 대신,
//! 여기 한 줄을 더하는 **보이는 편집**이 되어야 한다. `hmux mobile-gateway` 가
//! 같은 이유로 같은 모양을 쓰고, 두 목록은 같은 것을 담는다.
//!
//! 특히 나가지 않는 것: `capability_token`(Host 에 붙는 자격증명), 소켓 경로,
//! pid. 앞의 것은 비밀이고, 뒤의 둘은 폰의 커널에서 아무 뜻도 없다.
//!
//! # 왜 fence 성분은 전부 나가나
//!
//! `runner_instance`, `channel_epoch`, `host_instance_id`, `terminal_epoch` 은
//! 비밀이 아니라 **좌표**다. 폰이 attach 할 때 이 값들로 `expected_fence` 를
//! 만들어야 Host 가 받아들이고, Host 가 교체되면 값이 움직여 낡은 시도가
//! 거부된다. 빼면 폰은 붙을 수 없다.

use super::host::RecordedConversations;
use hmux_client::SessionDescriptor;
use hmux_ssh_transport::RemoteCatalogSession;

// 나가는 문서의 **모양**은 `dure-hub-protocol` 이 소유한다. 폰이 같은 모양을
// 읽어야 하고, 폰은 이 크레이트를 링크할 수 없기 때문이다(그쪽 머리말 참조).
// 여기 남는 것은 hmux 서술자를 그 모양으로 옮기는 일뿐 — 그 변환은 hmux 타입을
// 알아야 하고, 프로토콜 크레이트는 그것을 알지 않는다.
use dure_hub_protocol::catalog::SessionFailureSummary;
pub use dure_hub_protocol::catalog::{
    HUB_CATALOG_VERSION, HubBox, HubCatalog, HubCatalogEntry, UnreachableBox, encode,
};

/// 서술자 하나를 폰이 볼 형태로.
///
/// `String` 으로 복사하는 이유: 이 문서는 여러 상자의 결과를 모아 만들어지고,
/// 원본 서술자는 각 상자의 응답과 함께 사라진다. 빌림으로 두면 수명이 그 응답에
/// 묶여 합치는 쪽이 복잡해진다.
///
/// `recorded` is what this box's host records of its agents' conversations:
/// with it, an ended agent offers its last conversation.
#[must_use]
pub fn entry_from(
    descriptor: &SessionDescriptor,
    box_id: &str,
    box_label: &str,
    recorded: Option<&dyn RecordedConversations>,
) -> HubCatalogEntry {
    HubCatalogEntry {
        session_id: descriptor.session_id.clone(),
        session_name: descriptor.session_name.clone(),
        display_title: None,
        presentation: None,
        workspace_id: descriptor.workspace_id.clone(),
        session_class: serialized_name(&descriptor.session_class),
        lifecycle: serialized_name(&descriptor.lifecycle),
        provider_id: descriptor.provider_id.clone(),
        runner_principal: descriptor.runner_principal.clone(),
        runner_instance: descriptor.runner_instance.clone(),
        channel_epoch: descriptor.channel_epoch.clone(),
        host_instance_id: descriptor.host_instance_id.clone(),
        terminal_epoch: descriptor.terminal_epoch.clone(),
        capabilities: descriptor.capabilities.clone(),
        launch_program: descriptor.launch_program.clone(),
        conversation: super::conversation::offers_conversation(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
        ),
        background_work: super::conversation::offers_background_work(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
        ),
        approval_answer: super::conversation::offers_approval_answer(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
        ),
        question_answer: super::conversation::offers_question_answer(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
        ),
        conversation_watch: super::conversation::offers_conversation_watch(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
        ),
        prompt_while_working: super::conversation::offers_prompt_while_working(descriptor),
        prompt_images: super::conversation::offers_prompt_images(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
        ),
        paste_images: super::session_file::offers_paste_images(&descriptor.lifecycle),
        mark_read: false,
        resume_session: false,
        last_conversation: super::conversation::offers_last_conversation(
            &descriptor.session_class,
            &descriptor.provider_id,
            &descriptor.lifecycle,
            recorded,
        ),
        // Only what the phone's needs-person authority reads: the summary
        // prose, the exit details and the correlation id stay here.
        failure: descriptor
            .failure
            .as_ref()
            .map(|failure| SessionFailureSummary {
                code: failure.code.clone(),
                terminal_epoch: failure.terminal_epoch.clone(),
                occurred_unix_ms: failure.occurred_unix_ms.clone(),
            }),
        box_id: box_id.to_string(),
        box_label: box_label.to_string(),
    }
}

/// A remote host's session. Its conversation is not served yet
/// ([`conversation`](crate::conversation)), so the entry never offers one.
#[must_use]
pub fn remote_entry_from(
    descriptor: &RemoteCatalogSession,
    box_id: &str,
    box_label: &str,
) -> HubCatalogEntry {
    HubCatalogEntry {
        session_id: descriptor.session_id.clone(),
        session_name: descriptor.session_name.clone(),
        display_title: None,
        presentation: None,
        workspace_id: descriptor.workspace_id.clone(),
        session_class: serialized_name(&descriptor.session_class),
        lifecycle: serialized_name(&descriptor.lifecycle),
        provider_id: descriptor.provider_id.clone(),
        runner_principal: descriptor.runner_principal.clone(),
        runner_instance: descriptor.runner_instance.clone(),
        channel_epoch: descriptor.channel_epoch.clone(),
        host_instance_id: descriptor.host_instance_id.clone(),
        terminal_epoch: descriptor.terminal_epoch.clone(),
        capabilities: descriptor.capabilities.clone(),
        launch_program: descriptor.launch_program.clone(),
        conversation: false,
        background_work: false,
        approval_answer: false,
        question_answer: false,
        conversation_watch: false,
        prompt_while_working: false,
        prompt_images: false,
        // The hub offers pastes on these rows by its own host
        // ([`RemoteBoxes::takes_pastes`](crate::host::RemoteBoxes::takes_pastes)).
        paste_images: false,
        mark_read: false,
        last_conversation: false,
        resume_session: false,
        // The box's record of an unexpected exit, as `entry_from` copies this
        // computer's. A box whose `hmux` predates the failure listing sends
        // none, and the row is then what it was.
        failure: descriptor
            .failure
            .as_ref()
            .map(|failure| SessionFailureSummary {
                code: failure.code.clone(),
                terminal_epoch: failure.terminal_epoch.clone(),
                occurred_unix_ms: failure.occurred_unix_ms.clone(),
            }),
        box_id: box_id.to_string(),
        box_label: box_label.to_string(),
    }
}

/// hmux 가 이 값에 붙인 직렬화 이름.
///
/// 열거형을 JSON 으로 한 번 굽고 문자열을 꺼낸다. 우회처럼 보이지만 요점이
/// 있다: 이름을 정하는 곳이 hmux 하나로 남는다. 손으로 `match` 를 쓰면 변종이
/// 하나 늘 때 이 앱이 다른 이름을 붙이거나 컴파일이 멈추는데, 후자가 나아 보여도
/// 이 파일은 이름을 정할 권한이 없는 곳이다.
///
/// 문자열이 아닌 값이 나오면 — 열거형이 구조체 변종을 갖게 되면 — 그대로 JSON
/// 표기를 쓴다. 그건 프로토콜이 바뀐 것이고 폰 쪽에서 모르는 값으로 보이는 편이,
/// 여기서 조용히 빈 문자열이 되는 것보다 낫다.
#[must_use]
pub fn serialized_name<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        Ok(other) => other.to_string(),
        Err(error) => format!("<Serialization failed: {error}>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_hub::descriptor;

    /// A chat is offered only for a running managed agent this desktop can
    /// serve: an exited one takes no prompt, and a shell has no
    /// conversation.
    #[test]
    fn only_a_running_managed_agent_offers_a_conversation() {
        let mut managed = descriptor();
        managed.session_class = hmux_client::SessionClass::Managed;
        managed.provider_id = "claude".into();
        assert!(entry_from(&managed, "this-laptop", "이 노트북", None).conversation);

        let mut exited = managed.clone();
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert!(!entry_from(&exited, "this-laptop", "이 노트북", None).conversation);

        // The fixture is a standalone session.
        assert!(!entry_from(&descriptor(), "this-laptop", "이 노트북", None).conversation);
    }

    /// The records of a host that keeps none.
    struct Records;

    impl RecordedConversations for Records {
        fn recorded(&self, _: &hmux_client::SessionFence) -> Result<Option<String>, String> {
            unreachable!("the catalog never reads a record")
        }
    }

    /// An ended agent offers its last conversation only on a box whose host
    /// records the conversations its agents were on, and without reading the
    /// record: the read itself says whether there is one. A running agent
    /// offers its chat instead, and a shell never had a conversation.
    #[test]
    fn an_ended_agent_offers_its_last_conversation_where_the_host_records_it() {
        let mut ended = descriptor();
        ended.session_class = hmux_client::SessionClass::Managed;
        ended.provider_id = "codex".into();
        ended.lifecycle = hmux_client::SessionLifecycle::Exited;
        let records: Option<&dyn RecordedConversations> = Some(&Records);
        let offered = entry_from(&ended, "this-laptop", "이 노트북", records);
        assert!(offered.last_conversation);
        assert!(!offered.conversation);
        assert!(!entry_from(&ended, "this-laptop", "이 노트북", None).last_conversation);

        let mut running = ended.clone();
        running.lifecycle = hmux_client::SessionLifecycle::Ready;
        assert!(!entry_from(&running, "this-laptop", "이 노트북", records).last_conversation);

        let mut shell = descriptor();
        shell.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert!(!entry_from(&shell, "this-laptop", "이 노트북", records).last_conversation);
    }

    /// Background work is read from Claude Code's records only, so only a
    /// Claude Code agent this desktop serves a chat for advertises it.
    #[test]
    fn only_a_claude_agent_with_a_chat_offers_background_work() {
        let mut claude = descriptor();
        claude.session_class = hmux_client::SessionClass::Managed;
        claude.provider_id = "claude".into();
        assert!(entry_from(&claude, "this-laptop", "이 노트북", None).background_work);

        let mut codex = claude.clone();
        codex.provider_id = "codex".into();
        let codex = entry_from(&codex, "this-laptop", "이 노트북", None);
        assert!(codex.conversation);
        assert!(!codex.background_work);

        let mut exited = claude.clone();
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert!(!entry_from(&exited, "this-laptop", "이 노트북", None).background_work);
    }

    /// Every chat this desktop serves follows its transcript while the agent
    /// works: Claude Code and Codex transcripts are both read on from where
    /// a read ended.
    #[test]
    fn a_running_agent_with_a_chat_offers_its_transcript_watch() {
        let mut claude = descriptor();
        claude.session_class = hmux_client::SessionClass::Managed;
        claude.provider_id = "claude".into();
        assert!(entry_from(&claude, "this-laptop", "이 노트북", None).conversation_watch);

        let mut codex = claude.clone();
        codex.provider_id = "codex".into();
        assert!(entry_from(&codex, "this-laptop", "이 노트북", None).conversation_watch);

        let mut exited = claude;
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert!(!entry_from(&exited, "this-laptop", "이 노트북", None).conversation_watch);
        assert!(!entry_from(&descriptor(), "this-laptop", "이 노트북", None).conversation_watch);
    }

    /// Every chat this desktop serves takes pictures with a prompt, where the
    /// computer routes a picture to the session's program (Unix): Claude
    /// Code and Codex both read a picture by path. A shell or an exited agent
    /// has no chat to send them to.
    #[test]
    fn a_running_agent_with_a_chat_offers_pictures_with_a_prompt() {
        let mut claude = descriptor();
        claude.session_class = hmux_client::SessionClass::Managed;
        claude.provider_id = "claude".into();
        let offered = entry_from(&claude, "this-laptop", "이 노트북", None).prompt_images;
        assert_eq!(offered, cfg!(unix));

        let mut codex = claude.clone();
        codex.provider_id = "codex".into();
        let offered = entry_from(&codex, "this-laptop", "이 노트북", None).prompt_images;
        assert_eq!(offered, cfg!(unix));

        let mut exited = claude;
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert!(!entry_from(&exited, "this-laptop", "이 노트북", None).prompt_images);
        assert!(!entry_from(&descriptor(), "this-laptop", "이 노트북", None).prompt_images);
    }

    /// A picture pasted into any running session's terminal is saved here,
    /// where the computer routes a file to the session's program (Unix): a
    /// shell takes the path as an agent does. An exited one has no terminal
    /// to paste into.
    #[test]
    fn a_running_session_offers_to_save_a_pasted_picture() {
        let shell = descriptor();
        assert_eq!(
            entry_from(&shell, "this-laptop", "이 노트북", None).paste_images,
            cfg!(unix)
        );

        let mut exited = shell;
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert!(!entry_from(&exited, "this-laptop", "이 노트북", None).paste_images);
    }

    /// Approvals and questions are answered from the chat only where this
    /// desktop knows the provider's dialogs: Claude Code for now.
    #[test]
    fn only_a_claude_agent_with_a_chat_offers_answers() {
        let answers = |descriptor: &SessionDescriptor| {
            let entry = entry_from(descriptor, "this-laptop", "이 노트북", None);
            (entry.approval_answer, entry.question_answer)
        };
        let mut claude = descriptor();
        claude.session_class = hmux_client::SessionClass::Managed;
        claude.provider_id = "claude".into();
        assert_eq!(answers(&claude), (true, true));

        let mut codex = claude.clone();
        codex.provider_id = "codex".into();
        assert_eq!(answers(&codex), (false, false));

        let mut exited = claude;
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert_eq!(answers(&exited), (false, false));
    }

    /// A prompt during a turn is offered only where the provider's prompt
    /// takes typed input while it works (Claude Code for now) and the
    /// session's Host negotiates it: a Host started before the capability
    /// admits only a ready prompt.
    #[test]
    fn only_a_claude_agent_on_a_current_host_offers_a_prompt_while_working() {
        let mut claude = descriptor();
        claude.session_class = hmux_client::SessionClass::Managed;
        claude.provider_id = "claude".into();
        let older_host = entry_from(&claude, "this-laptop", "이 노트북", None);
        assert!(older_host.conversation);
        assert!(!older_host.prompt_while_working);

        claude
            .capabilities
            .push(hmux_client::AGENT_PROMPT_WHILE_WORKING_CAPABILITY.into());
        assert!(entry_from(&claude, "this-laptop", "이 노트북", None).prompt_while_working);

        let mut codex = claude.clone();
        codex.provider_id = "codex".into();
        assert!(!entry_from(&codex, "this-laptop", "이 노트북", None).prompt_while_working);

        let mut exited = claude;
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        assert!(!entry_from(&exited, "this-laptop", "이 노트북", None).prompt_while_working);
    }

    /// The Host's record of a provider that exited on its own reaches the
    /// phone as the three facts its needs-person authority reads, and nothing
    /// else of it: the summary prose and the correlation id stay here.
    #[test]
    fn an_exit_the_host_recorded_travels_as_its_summary() {
        assert_eq!(
            entry_from(&descriptor(), "this-laptop", "이 노트북", None).failure,
            None
        );

        let mut exited = descriptor();
        exited.lifecycle = hmux_client::SessionLifecycle::Exited;
        exited.failure = Some(hmux_client::SessionFailureDescriptor {
            correlation_id: "correlation-secret".into(),
            session_id: exited.session_id.clone(),
            workspace_id: exited.workspace_id.clone(),
            terminal_epoch: "terminal_1".into(),
            code: "provider_exited_at_sign_in".into(),
            phase: "running".into(),
            summary: "Claude Code exited at its sign-in screen".into(),
            exit_kind: "normal".into(),
            exit_code: Some(0),
            occurred_unix_ms: "1700000000000".into(),
            retry_posture: "manual".into(),
            provider_diagnostic: None,
        });
        let entry = entry_from(&exited, "this-laptop", "이 노트북", None);
        assert_eq!(
            entry.failure,
            Some(SessionFailureSummary {
                code: "provider_exited_at_sign_in".into(),
                terminal_epoch: "terminal_1".into(),
                occurred_unix_ms: "1700000000000".into(),
            })
        );
        let rendered = serde_json::to_string(&entry).unwrap();
        for kept in ["correlation-secret", "sign-in screen", "retry_posture"] {
            assert!(
                !rendered.contains(kept),
                "{kept} left the desktop: {rendered}"
            );
        }
    }

    #[test]
    fn only_a_known_local_conversation_after_an_unexpected_exit_can_resume() {
        use crate::session_resume::candidate;
        let mut source = descriptor();
        source.session_class = hmux_client::SessionClass::Managed;
        source.provider_id = "claude".into();
        source.lifecycle = hmux_client::SessionLifecycle::Exited;
        let mut row = entry_from(&source, "this", "Here", Some(&Records));
        assert!(!candidate(&row), "stopped by a person");
        row.failure = Some(SessionFailureSummary {
            code: "provider_exited".into(),
            terminal_epoch: row.terminal_epoch.clone(),
            occurred_unix_ms: "1700000000000".into(),
        });
        assert!(candidate(&row));
        row.presentation.get_or_insert_default().resting_since_ms = Some(5);
        assert!(!candidate(&row), "resting");
        row.presentation = None;
        row.lifecycle = "ready".into();
        assert!(!candidate(&row), "working");
        row.lifecycle = "exited".into();
        row.last_conversation = false;
        assert!(!candidate(&row), "no transcript service");
        row.last_conversation = true;
        row.failure.as_mut().unwrap().code = "provider_exited_at_sign_in".into();
        assert!(!candidate(&row));
        row.failure.as_mut().unwrap().code = "provider_exited".into();
        row.terminal_epoch = "another".into();
        assert!(!candidate(&row));
    }

    #[test]
    fn a_session_carries_the_coordinates_a_phone_needs_to_attach() {
        let entry = entry_from(&descriptor(), "this-laptop", "이 노트북", None);

        // fence 성분이 전부 있어야 폰이 expected_fence 를 만들 수 있다.
        assert_eq!(entry.runner_instance, "runner_1");
        assert_eq!(entry.channel_epoch, "1");
        assert_eq!(entry.host_instance_id, "host_1");
        assert_eq!(entry.terminal_epoch, "terminal_1");
        assert_eq!(entry.runner_principal, "local-user");
        // 그리고 어느 상자인지.
        assert_eq!(entry.box_id, "this-laptop");
        assert_eq!(entry.box_label, "이 노트북");
    }

    /// 이 시험이 이 모듈의 존재 이유다. 서술자를 그대로 직렬화했다면 토큰과
    /// 소켓 경로와 pid 가 함께 나간다.
    #[test]
    fn the_secret_and_the_meaningless_never_leave() {
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            chat_sessions: Vec::new(),
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: vec![entry_from(&descriptor(), "this-laptop", "이 노트북", None)],
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };

        let framed = encode(&catalog).expect("직렬화");
        let rendered = String::from_utf8_lossy(&framed);

        // 값과 필드 이름 양쪽을 본다 — 이름만 검사하면 값이 다른 필드에 담겨
        // 나가는 것을 놓치고, 값만 검사하면 빈 필드가 생기는 것을 놓친다.
        // `capability_token` 은 서술자에 아예 없다(따로 읽는다). 그래도
        // 이름을 검사 목록에 남긴다 — 언젠가 서술자에 들어오면 이 시험이
        // 먼저 말하게 하려고.
        for secret in [
            "capability_token",
            "/tmp/hmux/abc.sock",
            "address",
            "4242",
            "host_process",
            "start_marker",
        ] {
            assert!(
                !rendered.contains(secret),
                "{secret} 이 새어 나갔다: {rendered}"
            );
        }

        // 긍정 대조: 검색이 실제로 무언가를 찾을 수 있어야 한다. 없으면 위
        // 단언들은 비어 있는 문서에 대해서도 통과한다.
        assert!(rendered.contains("standalone_abc"), "{rendered}");
    }

    #[test]
    fn a_nameless_session_keeps_its_id_rather_than_becoming_null_text() {
        let mut source = descriptor();
        source.session_name = None;

        let entry = entry_from(&source, "b", "B", None);

        assert_eq!(entry.session_name, None);
        assert_eq!(entry.session_id, "standalone_abc");
    }

    /// 대답하지 못한 상자가 목록에서 조용히 사라지면 없는 상자로 읽힌다.
    #[test]
    fn an_unreachable_box_is_named_in_the_answer() {
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            chat_sessions: Vec::new(),
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: vec![UnreachableBox {
                box_id: "gate1".into(),
                box_label: "Gate1".into(),
                detail: "연결하지 못했습니다".into(),
            }],
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };

        let rendered = String::from_utf8_lossy(&encode(&catalog).unwrap()).into_owned();

        assert!(rendered.contains("Gate1"), "{rendered}");
        assert!(rendered.contains("연결하지 못했습니다"), "{rendered}");
    }

    #[test]
    fn the_frame_carries_its_own_length() {
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            chat_sessions: Vec::new(),
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };

        let framed = encode(&catalog).unwrap();

        let length = u32::from_be_bytes(framed[..4].try_into().unwrap()) as usize;
        assert_eq!(length, framed.len() - 4);
        let decoded: HubCatalog = serde_json::from_slice(&framed[4..]).unwrap();
        assert_eq!(decoded.hub_catalog_version, HUB_CATALOG_VERSION);
    }
}
