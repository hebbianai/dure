use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    ProviderIdV1, RuntimeKindIdV1, WorkflowLimitMenuDismissOutcomeV1, WorkflowPromptDeliverer,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, CreatedManagedSession,
    ManagedAgentStateReporter, ManagedAttachRequest, ManagedCreateRequest, ManagedSessionCreator,
    ManagedSessionStopper, ManagedStopRequest, PermissionMode, ProviderConversationIdentity,
    ReportWait, TerminalSurfaceAttachment,
};

use super::super::{HmuxWorkflowPromptDeliverer, startup_gate_report, workflow_session_fence};
use super::*;
use crate::fixture_executable::write_fixture_executable;

const CONVERSATION: &str = "conversation-1";
const QUOTA_LIMIT_MENU: &str = "Quota limit reached  (Google AI Ultra)\r\n\r\n> Add AI credits";
const OTHER_LIMIT_MENU: &str = "Out of AI credits  (Google AI Ultra)\r\n\r\n> Add AI credits";
const MODEL_MENU: &str = "Switch Model\r\n\r\n> Gemini 4 Neon";
const MENU_KEYS: &str = "Keyboard: ↑/↓ Navigate  enter Select  esc Close";
/// Draws `$1.menu`, keeps the first key it gets in `$1.key`, draws its
/// prompt again and then keeps the line it gets in `$1.prompt`.
const PROGRAM: &str = "#!/bin/sh
stty raw -echo
cat \"$1.menu\"
dd bs=1 count=1 2>/dev/null > \"$1.first\"
mv \"$1.first\" \"$1.key\"
cat \"$1.rest\"
stty -raw -echo
IFS= read -r prompt
printf '%s' \"$prompt\" > \"$1.line\"
mv \"$1.line\" \"$1.prompt\"
exec sleep 60
";
const PERSON_ACTIVE_PROGRAM: &str = "#!/bin/sh
stty raw -echo
cat \"$1.menu\"
dd bs=3 count=1 2>/dev/null > \"$1.person_key\"
mv \"$1.person_key\" \"$1.person_seen\"
dd bs=1 count=1 2>/dev/null > \"$1.after_tmp\"
mv \"$1.after_tmp\" \"$1.after_person\"
exec sleep 60
";

fn screen(below: &str) -> String {
    let rule = "─".repeat(80);
    format!("\x1b[2J\x1b[H\r\n{rule}\r\n>\r\n{rule}\r\n{below}\x1b[3;3H")
}

struct MenuFixture {
    name: &'static str,
    runtime: PathBuf,
    state: tempfile::TempDir,
    discovery_root: PathBuf,
    cwd: PathBuf,
    provider: PathBuf,
    created: CreatedManagedSession,
    session: WorkflowSessionGenerationV1,
}

impl MenuFixture {
    async fn start(
        runtime: &std::path::Path,
        name: &'static str,
        program: &str,
        menu: &str,
        conversation: &str,
        expected: OpenMenu,
    ) -> Self {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let cwd = state.path().canonicalize().unwrap();
        let provider = cwd.join("agy");
        write_fixture_executable(&provider, program.as_bytes());
        std::fs::write(
            cwd.join("agent.menu"),
            screen(&format!("{menu}\r\n\r\n{MENU_KEYS}")),
        )
        .unwrap();
        std::fs::write(cwd.join("agent.rest"), screen("? for shortcuts")).unwrap();
        let created = ManagedSessionCreator::new(runtime)
            .with_discovery_root(&discovery_root)
            .create(
                ManagedCreateRequest::new(
                    format!("dure-{name}-menu-create"),
                    format!("dure-{name}-menu"),
                    format!("dure-{name}-menu-workspace"),
                    "antigravity",
                    PermissionMode::Default,
                    &cwd,
                    vec![
                        provider.to_string_lossy().into_owned(),
                        cwd.join("agent").to_string_lossy().into_owned(),
                    ],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap();
        let descriptor = created.session().descriptor();
        let session = WorkflowSessionGenerationV1 {
            session_id: descriptor.session_id.clone(),
            workspace_id: descriptor.workspace_id.clone(),
            provider_id: ProviderIdV1::new("antigravity").unwrap(),
            runner_principal: descriptor.runner_principal.clone(),
            runner_instance: descriptor.runner_instance.clone(),
            channel_epoch: descriptor.channel_epoch.clone(),
            host_instance_id: descriptor.host_instance_id.clone(),
            terminal_epoch: descriptor.terminal_epoch.clone(),
        };
        let fence = workflow_session_fence(&session).unwrap();
        let reporter = ManagedAgentStateReporter::new(runtime, &cwd, ReportWait::Patient)
            .with_discovery_root(&discovery_root);
        let attach = ManagedAttachRequest::new(&session.session_id, &session.workspace_id).unwrap();
        let failed = AgentStateReport {
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::Error,
            conversation_identity: Some(ProviderConversationIdentity {
                provider_id: "antigravity".into(),
                conversation_id: CONVERSATION.into(),
                previous_conversation_id: None,
                expected_fence: Some(fence.clone()),
            }),
            ..startup_gate_report()
        };
        let reported = fence.clone();
        tokio::task::spawn_blocking(move || {
            reporter.report_agent_state_for_fence(attach, failed, reported)
        })
        .await
        .unwrap()
        .unwrap();
        let catalog = LocalSessionCatalog::new(&discovery_root);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let surface =
                TerminalSurfaceAttachment::connect_local_agent_prompt(&catalog, &fence).unwrap();
            let menu = menu_on(&surface, conversation);
            let _ = surface.detach();
            if menu.is_some() {
                assert_eq!(menu, Some(expected), "{name}");
                break;
            }
            assert!(Instant::now() < deadline, "{name}: no menu drawn");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Self {
            name,
            runtime: runtime.to_path_buf(),
            state,
            discovery_root,
            cwd,
            provider,
            created,
            session,
        }
    }

    fn file(&self, kind: &str) -> PathBuf {
        self.cwd.join(format!("agent.{kind}"))
    }

    fn deliverer(&self) -> HmuxWorkflowPromptDeliverer {
        HmuxWorkflowPromptDeliverer::new(
            self.discovery_root.clone(),
            Arc::new(crate::provider_extension::test_bundled_provider_registry(
                "antigravity",
                self.provider.to_str().unwrap(),
                false,
            )),
        )
    }

    fn delivery_request(&self, conversation: &str) -> WorkflowPromptDeliveryRequestV1 {
        WorkflowPromptDeliveryRequestV1 {
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            delivery_idempotency_key: format!("dure-{}-menu-delivery", self.name),
            session: self.session.clone(),
            intent: WorkflowPromptDeliveryIntentV1::ExistingConversation {
                provider_conversation_id: conversation.into(),
            },
            handoff: "go on".into(),
            start_wait: None,
        }
    }

    fn stop(self) {
        let descriptor = self.created.session().descriptor();
        let stop = ManagedStopRequest::new(
            format!("dure-{}-menu-stop", self.name),
            &descriptor.session_id,
            &descriptor.workspace_id,
        )
        .and_then(|request| {
            request.with_expected_fence(
                &descriptor.runner_principal,
                &descriptor.runner_instance,
                descriptor.channel_epoch.parse().unwrap(),
                &descriptor.host_instance_id,
                &descriptor.terminal_epoch,
            )
        })
        .unwrap();
        ManagedSessionStopper::new(&self.runtime, self.state.path())
            .with_discovery_root(&self.discovery_root)
            .stop(stop)
            .unwrap();
    }
}

fn runtime_bin() -> PathBuf {
    PathBuf::from(
        std::env::var_os("DURE_QA_HMUX_RUNTIME")
            .expect("DURE_QA_HMUX_RUNTIME must point to hmux-runtime"),
    )
    .canonicalize()
    .unwrap()
}

/// The prompt that goes on after a limit closes the other limit-menu titles
/// with Escape and is typed at the prompt behind it; on a Host listing
/// `limit_menu_dismiss_v1`, `"Quota limit reached"` is left to the Host's
/// guarded Escape so `past` refuses the prompt without writing anything. It
/// also presses nothing in a menu the person opened, nor for another
/// conversation.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME"]
async fn going_on_after_a_limit_closes_its_menu_uses_real_hmux() {
    let runtime = runtime_bin();
    for (name, menu, shown, conversation, closes) in [
        (
            "other-limit",
            OTHER_LIMIT_MENU,
            OpenMenu::AtLimit,
            CONVERSATION,
            true,
        ),
        (
            "quota-limit",
            QUOTA_LIMIT_MENU,
            OpenMenu::AtLimit,
            CONVERSATION,
            false,
        ),
        ("model", MODEL_MENU, OpenMenu::Other, CONVERSATION, false),
        (
            "other-conv",
            OTHER_LIMIT_MENU,
            OpenMenu::Other,
            "conversation-2",
            false,
        ),
    ] {
        let fixture = MenuFixture::start(&runtime, name, PROGRAM, menu, conversation, shown).await;
        let delivered = fixture
            .deliverer()
            .deliver(fixture.delivery_request(conversation))
            .await;
        if closes {
            delivered.expect("the prompt goes in behind the closed menu");
            let deadline = Instant::now() + Duration::from_secs(10);
            while !fixture.file("prompt").exists() {
                assert!(Instant::now() < deadline, "the prompt was not read");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert_eq!(std::fs::read(fixture.file("key")).unwrap(), b"\x1b");
            assert_eq!(std::fs::read(fixture.file("prompt")).unwrap(), b"go on");
        } else {
            let refused = delivered.unwrap_err();
            assert_eq!(refused.code, "workflow_prompt_state_stale", "{name}");
            assert!(!refused.may_have_written);
            assert!(
                !fixture.file("key").exists(),
                "a key reached the person's menu"
            );
        }
        fixture.stop();
    }
}

/// On a Host listing `limit_menu_dismiss_v1`, once a person has typed a key
/// into Antigravity's `"Quota limit reached"` menu within the last minute,
/// both guarded dismiss and a prompt that goes on write nothing to the PTY
/// (#5049).
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME"]
async fn new_host_quota_limit_menu_with_recent_person_key_writes_nothing_uses_real_hmux() {
    let runtime = runtime_bin();
    let fixture = MenuFixture::start(
        &runtime,
        "person-active",
        PERSON_ACTIVE_PROGRAM,
        QUOTA_LIMIT_MENU,
        CONVERSATION,
        OpenMenu::AtLimit,
    )
    .await;
    assert!(
        fixture
            .created
            .session()
            .descriptor()
            .lists_capability(LIMIT_MENU_DISMISS_CAPABILITY)
    );
    fixture
        .created
        .session()
        .send_input(b"\x1b[B".to_vec())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fixture.file("person_seen").exists() {
        assert!(Instant::now() < deadline, "person key did not reach menu");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        std::fs::read(fixture.file("person_seen")).unwrap(),
        b"\x1b[B"
    );

    let deliverer = fixture.deliverer();
    assert_eq!(
        deliverer
            .dismiss_limit_menu(fixture.session.clone())
            .await
            .unwrap(),
        WorkflowLimitMenuDismissOutcomeV1::Refused {
            person_active: true
        }
    );
    let refused = deliverer
        .deliver(fixture.delivery_request(CONVERSATION))
        .await
        .expect_err("a prompt that goes on must refuse when the Host owns the menu");
    assert_eq!(refused.code, "workflow_prompt_state_stale");
    assert!(!refused.may_have_written);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !fixture.file("after_person").exists(),
        "neither Escape nor the prompt may be written while the person is active in the menu"
    );
    fixture.stop();
}
