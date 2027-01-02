use crate::support::backend_log::event::*;
use serde_json::Value;
use std::time::Duration;

/// Compiles only while none of these is a [`LogField`]: with one, `probe`
/// would be there twice, and the call could not choose. A new type made
/// for text would pass, so the seal and a review of this file stay the
/// guard against that.
#[test]
fn the_types_text_usually_comes_in_are_no_fields() {
    trait OnlyOnce<Which> {
        fn probe() {}
    }
    struct AsField;
    impl<T: ?Sized> OnlyOnce<()> for T {}
    impl<T: ?Sized + LogField> OnlyOnce<AsField> for T {}

    macro_rules! not_a_field {
        ($($kind:ty),* $(,)?) => { $(<$kind as OnlyOnce<_>>::probe();)* };
    }
    not_a_field!(
        str,
        &'static str,
        String,
        Box<str>,
        std::borrow::Cow<'static, str>,
        std::path::Path,
        std::path::PathBuf,
        std::ffi::OsString,
        [u8],
        Vec<u8>,
        char,
        std::io::Error,
        Value,
        std::panic::Location<'static>,
        crate::ControlPlaneError,
    );
}

#[test]
fn only_an_id_of_dures_own_shape_is_a_generation() {
    let digits = "0123456789abcdef0123456789abcdef";
    assert!(Generation::of(&format!("local-v1-{digits}")).is_some());
    for other in [
        digits.to_string(),
        format!("local-v1-{digits}0"),
        format!("local-v1-{}", digits.to_uppercase()),
        "local-v1-a-token-someone-passed".into(),
        "sk-0123456789abcdef0123456789abcdef".into(),
    ] {
        assert!(Generation::of(&other).is_none(), "{other}");
    }
}

#[test]
fn only_ids_of_dures_own_shape_are_an_agent_or_a_runtime() {
    let digits = "0123456789abcdef0123456789abcdef";
    assert!(AgentRef::of(&format!("agent-{digits}")).is_some());
    assert!(RuntimeRef::of(&format!("codex-runtime-{}", &digits[..24])).is_some());
    assert!(RuntimeRef::of(&format!("opencode-runtime-{}", &digits[..24])).is_some());
    for other in [
        format!("agent-{}", digits.to_uppercase()),
        format!("agent-{digits}0"),
        "agent-my-secret-name".into(),
        digits.to_string(),
    ] {
        assert!(AgentRef::of(&other).is_none(), "{other}");
    }
    for other in [
        format!("codex-runtime-{digits}"),
        format!("someone-runtime-{}", &digits[..24]),
        format!("codex-runtime-{}", &digits.to_uppercase()[..24]),
        "codex-runtime-/home/someone/.ssh".into(),
    ] {
        assert!(RuntimeRef::of(&other).is_none(), "{other}");
    }
}

#[test]
fn each_kind_of_id_takes_the_shapes_dure_gives_it_and_never_a_key() {
    let hex = |length: usize| "0123456789abcdef".repeat(4)[..length].to_string();
    let agent = |id: &str| AgentId::of(&dure_app::AgentIdV1::new(id).unwrap());
    let conversation =
        |id: &str| ConversationId::of(&dure_app::AgentInteractionSessionIdV1::new(id).unwrap());
    let change = |id: &str| ChangeId::of(&dure_app::OperationIdV1::new(id).unwrap());
    for id in [
        format!("agent-{}", hex(32)),
        "agent-V1StGXR8".into(),
        format!("agent-workflow-{}", hex(64)),
    ] {
        assert_eq!(agent(&id).unwrap().value(), id);
    }
    for provider in ["claude", "codex", "opencode", "pi"] {
        let id = format!("{provider}-chat-{}", hex(24));
        assert_eq!(conversation(&id).unwrap().value(), id);
    }
    let id = format!("runtime-transition-{}", hex(64));
    assert_eq!(change(&id).unwrap().value(), id);

    for other in [
        // A capability has a word and hexadecimal digits as well.
        format!("capability-interaction-{}", hex(48)),
        format!("capability-worker-wake-{}", hex(64)),
        hex(32),
        hex(64),
        "jane".into(),
        format!("agent-jane-{}", hex(32)),
        format!("agent-{}", hex(48)),
        format!("agent-{}", hex(32).to_uppercase()),
        format!("jane-chat-{}", hex(24)),
        format!("codex-chat-{}", hex(48)),
        format!("runtime-transition-jane-{}", hex(64)),
    ] {
        assert_eq!(agent(&other), None, "{other}");
        assert_eq!(conversation(&other), None, "{other}");
        assert_eq!(change(&other), None, "{other}");
    }
}

#[test]
fn a_phones_answer_is_logged_by_ids_alone_and_each_on_its_own() {
    let hex = "0123456789abcdef".repeat(2);
    let answered = |phone: &str, session: &str, ask: &str| {
        phone_answered(
            PhoneId::of(phone),
            SessionId::of(session),
            AskId::of(ask),
            PhoneAnswerKind::Question,
            PhoneAnswerOutcome::Written,
        )
    };
    let phone = format!("device_{}", &hex[..16]);
    for session in [
        format!("session-{hex}"),
        format!("session_{hex}"),
        format!("runtime-native-{hex}"),
        format!("managed_shell_{hex}"),
        format!("managed_rehost_{hex}"),
        "term-4Kvv4TPp".into(),
        "agent-xiM8m561".into(),
    ] {
        let event = answered(&phone, &session, "attention-7");
        let fields: Vec<_> = event.fields().map(|(_, value)| value.clone()).collect();
        let said = ["question", "written"];
        let expected = [phone.as_str(), &session, "attention-7", said[0], said[1]];
        assert_eq!(fields, expected);
        assert!(!event.repeats(&answered(&phone, &session, "attention-8")));
    }
    let event = answered("Jane's phone", "session-jane", "attention-which database?");
    for name in ["phone", "session", "ask"] {
        assert_eq!(event.field(name), Some(&Value::Null), "{name}");
    }
}

#[test]
fn a_reason_has_the_shape_of_a_code() {
    assert!(Reason::of("agent_queue_store_failed").is_some());
    for other in [
        "",
        "Could not read it",
        "/home/jane",
        "jane@example.com",
        "a-b",
    ] {
        assert!(Reason::of(other).is_none(), "{other}");
    }
}

#[test]
fn a_refusal_of_the_system_is_its_number_alone() {
    let refused = std::io::Error::from_raw_os_error(libc::ENOSPC);
    assert_eq!(refused.system_code(), Some(SystemCode(libc::ENOSPC)));
    let within = crate::ControlPlaneError::from(refused);
    assert_eq!(within.system_code(), Some(SystemCode(libc::ENOSPC)));
    let own = std::io::Error::other("/home/jane/secret can't be read");
    assert_eq!(own.system_code(), None);
    let said = crate::ControlPlaneError::Message("/home/jane/secret".into());
    assert_eq!(said.system_code(), None);
}

#[test]
fn an_event_that_differs_only_in_what_it_measured_is_the_same_again() {
    let lost = |seconds| earlier_backend_lost(Duration::from_secs(seconds));
    assert!(lost(1).repeats(&lost(2)));
    let gone = |code| {
        chat_helper_gone(
            HelperStage::Running,
            HelperEnd::Exited,
            Some(SystemCode(code)),
        )
    };
    assert!(gone(1).repeats(&gone(1)));
    assert!(!gone(1).repeats(&gone(2)));
    assert!(!gone(1).repeats(&lost(1)));
}

#[test]
fn loop_panics_are_counted_per_task_across_retry_delays() {
    let panic = |task, seconds| background_loop_panicked(task, Duration::from_secs(seconds));
    let first = panic(BackgroundLoop::PullRequests, 1);
    assert_eq!(first.field("task"), Some(&Value::from("pull_requests")));
    assert_eq!(first.field("retry_after"), Some(&Value::from(1000)));
    assert!(first.repeats(&panic(BackgroundLoop::PullRequests, 2)));
    assert!(!first.repeats(&panic(BackgroundLoop::Schedules, 1)));
}

#[test]
fn request_deadline_exceeded_logs_known_operation_elapsed_and_fixed_code() {
    let named = |operation| {
        BackendOperation::of(
            operation,
            &[
                &[
                    "agent_conversation.deliver_input",
                    "agent_conversation.read",
                    "agent_runtime.projection.inspect",
                ],
                &["agent_unfinished.list"],
            ],
        )
    };
    assert_eq!(named("unknown.secret.path").value(), "other");
    assert_eq!(
        named("agent_unfinished.list").value(),
        "agent_unfinished.list"
    );
    let deadline = |operation, elapsed, step| {
        request_deadline_exceeded(
            named(operation),
            Duration::from_millis(elapsed),
            RequestDeadlineCode::BackendRequestDeadlineExceeded,
            step,
            None,
            None,
            None,
        )
    };
    let deliver = "agent_conversation.deliver_input";
    let first = deadline(deliver, 20_005, None);
    assert!(first.repeats(&deadline(deliver, 20_500, None)));
    assert!(!first.repeats(&deadline("agent_conversation.read", 20_005, None)));
    let projection = "agent_runtime.projection.inspect";
    let lock = deadline(projection, 20_005, Some(RequestStep::AgentLock));
    assert!(!lock.repeats(&deadline(projection, 20_005, Some(RequestStep::HmuxProbe))));
}
