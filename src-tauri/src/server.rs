//! 로컬 CLI 서버 — `hebbian` CLI가 앱에 요청(spawn 등 상태가 필요한 동작)을
//! 보내는 진입점. 127.0.0.1에만 바인딩하고 토큰으로 가드한다. 요청은 프론트
//! 엔드로 이벤트(`cli:request`)를 던져 처리하게 하고(앱의 실제 에이전트 생성
//! 로직 재사용), 결과는 프론트가 다시 기록하는 레지스트리 파일로 피드백된다.
//! Managed Hmux input crosses this authenticated boundary and reaches the Host
//! through the app's typed terminal-surface command path.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};
use tiny_http::{Header, Method, Response};

mod frontend_receipt;
pub(crate) mod launch_queries;
mod listener;
mod managed_claude;
mod ordered_reports;
mod replayable_request;
mod request_broker;
use frontend_receipt::{
    dispatch_frontend_receipt, remote_receipt_busy, wait_for_frontend_receipt, waits_on_remote_host,
};
use listener::{ListenerHealth, LocalApiListener};
use replayable_request::replayable_frontend_request;
pub use request_broker::CliRequestBroker;
use request_broker::{CliRequestRegistration, CliRequestRegistrationError};
#[cfg(debug_assertions)]
mod window_focus_qa;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const PANE_OPERATION_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const HMUX_CREATE_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
const HMUX_UPGRADE_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
const HMUX_REHOST_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const HMUX_CONVERSION_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const HMUX_STOP_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const HMUX_CLEANUP_EXITED_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
// Covers a draft-guarded send's bounded Host wait (at most 60 s) plus the
// ordinary delivery budget, so a waiting send is never cut off mid-write.
const HMUX_INPUT_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
const HMUX_REMOTE_SHELL_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
// Adding an SSH project must reach the host first; its TCP connect alone may
// take 10s. Stays under the CLI's 60s deadline so the real outcome is reported.
const PROJECT_ADD_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
// Reading a Host's trusted keys runs `ssh -G` and `ssh-keygen`; adding one also
// opens its route and reads the key its server shows, with a connection's 20 s
// for the key exchange.
const SSH_HOST_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(50);
const SPAWN_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
const WORKSPACE_IMPORT_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
// Admission plus the OS notification request, which first reads the
// notification settings; both are quick, but a loaded machine can pass 2 s.
const AGENT_NOTIFY_CLAIMED_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REQUEST_BODY_BYTES: u64 = 64 * 1024;
const CLI_API_VERSION: u32 = 1;
const SERVER_CAPABILITIES: &[&str] = &[
    managed_claude::HOST_REPORT_CAPABILITY,
    managed_claude::CAUSAL_HOST_REPORT_CAPABILITY,
    "performance_report.terminal_input_v1",
    "provider_transcript.read_v1",
    "quick_commands_v1",
    "pane_actions.arguments_results_v1",
    "terminal_pane.create_v1",
    "space.create_background_v1",
    "pane.move_v1",
    "mobile_pane.open_v1",
    "file_pane.open_v1",
    // `/pane/open` with `placement: "window"` presents one local file in the
    // reusable presentation window instead of a Space pane.
    "file_window.present_v1",
    "project_registration.add_v1",
    "ssh_hosts.add_v1",
    "ssh_hosts.get_v1",
    "worktree.presentation_export_v1",
    "browser.presentation_v1",
    "unopened_agents.visibility_v1",
    "agent.launch_preference_v1",
    "agent.launch_account_v1",
    "agent.run_background_v1",
    "hmux.input.draft_guard_v1",
    // `/hmux/attach` accepts an Agent's current native runtime without a Run
    // record (the `agent_runtime` identity) and never launches a provider.
    "hmux.attach.agent_runtime_v1",
    // Run presentation requests may carry the Run's `parent` Session, which
    // groups a lead's workers in the Spaces list.
    "agent.run_parent_v1",
    // Run presentation requests may carry `startedAtMs`, which commits a
    // lead's concurrent workers in start order.
    "agent.run_start_order_v1",
    // `/agent/notify` shows one message from an agent or a command to the
    // person, under the Rust-owned rate limit in `agent_notice`.
    "agent.notify_v1",
    // A Run presentation's `parent` may also be the Agent that started the
    // Run (`{ agentId }`), a Chat agent with no Session of its own.
    "agent.run_parent_agent_v1",
    // `/pane/close` may carry the `expectedBinding` its caller read from the
    // client projection; the close refuses a pane bound to another session.
    "pane.close_expected_binding_v1",
    // `/agents/manager-choice` puts existing agents under another agent of
    // their project, or at the top level, for a CLI older than the backend's
    // `agent_manager.v1`, by forwarding to the backend (#1288). Remove it one
    // release after 0.2.93.
    "agents.manager_choice_v1",
];

/// Features negotiated inside a listed capability's own contract, so a
/// feature takes no capability slot (#1289). A CLI uses one only when the
/// capability is listed as well.
const SERVER_CAPABILITY_FEATURES: CapabilityFeatures = CapabilityFeatures(&[
    (
        "agent.run_background_v1",
        // A Run pane presentation may carry `workerColumnFloor: true`: a new
        // worker whose lead's column has no readable cell left then continues
        // without a pane, and the answer carries the registered Agent with
        // `reason: "worker_column_full"` (#1304). With `app_host_target_v1`
        // any Run or Agent presentation of an SSH backend may carry
        // `appHostId`, the registered Host that backend is linked to, which
        // tells two Hosts at one address apart (#2245).
        &["worker_column_floor_v1", "app_host_target_v1"],
    ),
    (
        "ssh_hosts.get_v1",
        // The answer carries `trust`: the keys OpenSSH trusts for the Host,
        // or why there are none (#1787). With `profile_pins_v1`,
        // `/ssh/hosts/pin` has the app write a backend profile's pinned host
        // keys from the keys it trusts for the Host, under its own trust
        // lock; a CLI then never writes them itself (#2232).
        &["trusted_keys_v1", "profile_pins_v1"],
    ),
    (
        "ssh_hosts.add_v1",
        // The receipt carries `trust`: the key the Host's server showed and
        // whether it is trusted (#1787). With `given_fingerprint_v1` the
        // request may carry `fingerprint`, and `trust.given` says what became
        // of it. With `key_v1`, `/ssh/hosts/key` checks a registered Host's
        // key again and takes a fingerprint the same way. With `key_wait_v1`,
        // `/ssh/hosts/key/ask` reads the card's ask for a Host's key without
        // a window or a dial, for `dure client host key --wait`. With
        // `asked_by_v1`, `add` and `key` may carry `askerSessionId`: the
        // Session the CLI ran in, whose Agent the card names as the one that
        // asked, as the CLI's word only. With `ports_v1`, `/ssh/hosts/ports`
        // lists the ports the Host user's own processes listen on, and
        // forwards or stops one as the Host's Ports do (#1944).
        &[
            "key_check_v1",
            "given_fingerprint_v1",
            "key_v1",
            "key_wait_v1",
            "asked_by_v1",
            "ports_v1",
        ],
    ),
]);

/// Each capability with its features, serialized as one JSON object.
#[derive(Clone, Copy)]
struct CapabilityFeatures(&'static [(&'static str, &'static [&'static str])]);

impl Serialize for CapabilityFeatures {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().copied())
    }
}
/// Whether the window that shows the app's alerts claims `action`
/// (`src/lib/workspace/window/alertingWindow.ts`): main while it is open,
/// otherwise the full window torn out first.
fn claimed_by_alerting_window(action: &str) -> bool {
    action == "agent.notify"
}

/// The window a request must find open to be delivered. Every window hears
/// it, so one the alerting window claims still reaches a torn-out window a
/// person went on in after closing main; every other request, and one that
/// names its window, keeps `window_label`.
fn delivering_window_label(
    action: &str,
    params: &Value,
    window_label: &str,
    is_open: impl Fn(&str) -> bool,
    any_open_full_window: impl FnOnce() -> Option<String>,
) -> String {
    if claimed_by_alerting_window(action)
        && params.get("windowLabel").is_none()
        && !is_open(window_label)
    {
        if let Some(label) = any_open_full_window() {
            return label;
        }
    }
    window_label.to_owned()
}

fn claimed_request_timeout(action: &str) -> Duration {
    match action {
        "agent.present" | "browser.present" | "hmux.attach" | "pane.act" | "pane.open"
        | "pane.move" => PANE_OPERATION_CLAIMED_REQUEST_TIMEOUT,
        "hmux.create" => HMUX_CREATE_CLAIMED_REQUEST_TIMEOUT,
        "hmux.upgrade" => HMUX_UPGRADE_CLAIMED_REQUEST_TIMEOUT,
        "hmux.rehost" | "agent.reuse" => HMUX_REHOST_CLAIMED_REQUEST_TIMEOUT,
        "hmux.convert" => HMUX_CONVERSION_CLAIMED_REQUEST_TIMEOUT,
        "hmux.stop" => HMUX_STOP_CLAIMED_REQUEST_TIMEOUT,
        "hmux.cleanup-exited" => HMUX_CLEANUP_EXITED_CLAIMED_REQUEST_TIMEOUT,
        "agent.input" | "hmux.input" => HMUX_INPUT_CLAIMED_REQUEST_TIMEOUT,
        "hmux.remote-shell" => HMUX_REMOTE_SHELL_CLAIMED_REQUEST_TIMEOUT,
        "project.add" => PROJECT_ADD_CLAIMED_REQUEST_TIMEOUT,
        "ssh.host.add" | "ssh.host.get" | "ssh.host.key" | "ssh.host.pin" | "ssh.host.ports" => {
            SSH_HOST_CLAIMED_REQUEST_TIMEOUT
        }
        "spawn" => SPAWN_CLAIMED_REQUEST_TIMEOUT,
        "agent.notify" => AGENT_NOTIFY_CLAIMED_REQUEST_TIMEOUT,
        "sessions.recent"
        | "workspace.import.preview"
        | "workspace.import.status"
        | "workspace.import.apply" => WORKSPACE_IMPORT_CLAIMED_REQUEST_TIMEOUT,
        _ => CLAIMED_REQUEST_TIMEOUT,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerDescriptor {
    app_instance_lock_version: u8,
    schema_version: u32,
    api_version: u32,
    package_version: &'static str,
    build_id: &'static str,
    port: u16,
    token: String,
    /// Report 스코프 전용 토큰 — 훅처럼 에이전트 세션 내부에서 도는 코드는
    /// 이 토큰만 쓰게 해 세션 조작 라우트 접근을 차단한다(additive 필드,
    /// 구 CLI는 무시하고 `token`을 계속 쓴다).
    report_token: String,
    channel: String,
    generation: String,
    process_id: u32,
    started_at_unix_ms: u128,
    capabilities: &'static [&'static str],
    capability_features: CapabilityFeatures,
    /// Written only once the local API listener has given up, so a CLI that
    /// cannot reach the app can tell why.
    #[serde(skip_serializing_if = "Option::is_none")]
    local_api: Option<ListenerHealth>,
}

/// A3: 라우트가 요구하는 토큰 스코프. Report는 fire-and-forget 보고(훅 등
/// 에이전트 세션 내부에서 도는 코드에 노출되는 경로)만 허용하고, Control은
/// 세션 생성·조작 전권이다. 같은 사용자 프로세스는 server.json을 읽을 수
/// 있으므로 이는 완전한 방어가 아니라 토큰이 훅 설정·transcript·원격으로
/// 이동할 때의 blast radius를 줄이는 계층이다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RouteScope {
    Report,
    Control,
}

struct FrontendRoute {
    method: Method,
    path: &'static str,
    action: &'static str,
    waits_for_receipt: bool,
    scope: RouteScope,
    /// 파괴적 라우트는 body에 `confirm: true`가 없으면 428로 거절한다.
    /// 스크립트 사고(mass-stop) 방지용 풋건 가드다 — adversarial 방어가
    /// 아니며, 그건 스코프 토큰과 OS 격리의 몫이다.
    destructive: bool,
}

/// 프론트엔드로 위임되는 라우트의 단일 진실 테이블. 새 라우트는 반드시
/// 여기(또는 아래 required_scope의 직접 처리 allowlist)에 분류를 선언해야
/// 한다 — allowlist 소스 스캔 테스트가 미분류 라우트 추가를 막는다.
const FRONTEND_ROUTES: &[FrontendRoute] = &[
    FrontendRoute {
        method: Method::Post,
        path: "/agent/run-background",
        action: "agent.run-background",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    // One message for the person. It waits for the receipt so the caller
    // learns what was shown, which makes it a Control route: report-scope
    // routes are fire-and-forget.
    FrontendRoute {
        method: Method::Post,
        path: "/agent/notify",
        action: "agent.notify",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/agent/launch-account",
        action: "agent.launch-account",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/agent/launch-preference",
        action: "agent.launch-preference",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/agents/unopened/visibility",
        action: "agents.unopened.visibility",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/agents/manager-choice",
        action: "agents.manager-choice",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/browser/present",
        action: "browser.present",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/quick-commands",
        action: "quick-commands",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/spawn",
        action: "spawn",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/agent/reuse",
        action: "agent.reuse",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/agent/present",
        action: "agent.present",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    // Compatibility action for the first managed-input CLI release. Keep
    // the legacy action name so the frontend adapter can prefer sessionId
    // over a potentially ambiguous human name.
    FrontendRoute {
        method: Method::Post,
        path: "/agent/input",
        action: "agent.input",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    // 실행 중인 앱에서 리로드 없이 워크스페이스 성능 리포트를 덤프한다
    // (qa.autorun+웹뷰 리로드 의존 제거 — bd 9c9). 읽기 전용이지만 데스크탑·
    // 세션 구성이 드러나므로 Control 스코프다.
    FrontendRoute {
        method: Method::Post,
        path: "/perf/report",
        action: "perf.report",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/diagnostics",
        action: "app.diagnostics",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/sessions/recent",
        action: "sessions.recent",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/worktree/presentation/export",
        action: "worktree.presentation.export",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/workspace/import/preview",
        action: "workspace.import.preview",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/workspace/import/status",
        action: "workspace.import.status",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/workspace/import/apply",
        action: "workspace.import.apply",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: true,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/workspace/open-external",
        action: "workspace.open-external",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/space/create",
        action: "space.create",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    // Deprecated compatibility alias for pre-Space clients.
    FrontendRoute {
        method: Method::Post,
        path: "/desktop/create",
        action: "desktop.create",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/pane/open",
        action: "pane.open",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/pane/create",
        action: "pane.create",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/space/activate",
        action: "space.activate",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    // Deprecated compatibility alias for pre-Space clients.
    FrontendRoute {
        method: Method::Post,
        path: "/desktop/activate",
        action: "desktop.activate",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/pane/close",
        action: "pane.close",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: true,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/pane/move",
        action: "pane.move",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    // Agent-operability surface: pane status and named pane actions resolve
    // through the exact UI handlers registered by the mounted pane.
    FrontendRoute {
        method: Method::Post,
        path: "/pane/state",
        action: "pane.state",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/pane/act",
        action: "pane.act",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/observe",
        action: "hmux.observe",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/attach",
        action: "hmux.attach",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/ssh/hosts/add",
        action: "ssh.host.add",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/ssh/hosts/get",
        action: "ssh.host.get",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/ssh/hosts/key",
        action: "ssh.host.key",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    // Writes only keys the app trusts for the Host already, and only where
    // they are the ones the request names (#2232).
    FrontendRoute {
        method: Method::Post,
        path: "/ssh/hosts/pin",
        action: "ssh.host.pin",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/ssh/hosts/ports",
        action: "ssh.host.ports",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/project/add",
        action: "project.add",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/create",
        action: "hmux.create",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/upgrade",
        action: "hmux.upgrade",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/rehost",
        action: "hmux.rehost",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/convert",
        action: "hmux.convert",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/stop",
        action: "hmux.stop",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: true,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/cleanup-exited",
        action: "hmux.cleanup-exited",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: true,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/input",
        action: "hmux.input",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
    FrontendRoute {
        method: Method::Post,
        path: "/hmux/remote-shell",
        action: "hmux.remote-shell",
        waits_for_receipt: true,
        scope: RouteScope::Control,
        destructive: false,
    },
];

fn frontend_route(method: &Method, url: &str) -> Option<&'static FrontendRoute> {
    FRONTEND_ROUTES
        .iter()
        .find(|route| route.method == *method && route.path == url)
}

fn frontend_window_label(params: &Value) -> Result<&str, ()> {
    match params.get("windowLabel") {
        None => Ok("main"),
        Some(Value::String(label))
            if !label.is_empty()
                && label.len() <= 128
                && label.chars().all(|character| {
                    character.is_ascii_alphanumeric() || "-_".contains(character)
                }) =>
        {
            Ok(label)
        }
        Some(_) => Err(()),
    }
}

/// 테스트 편의 조회 — 라우트의 (action, waits_for_receipt) 쌍.
#[cfg(test)]
fn frontend_action(method: &Method, url: &str) -> Option<(&'static str, bool)> {
    frontend_route(method, url).map(|route| (route.action, route.waits_for_receipt))
}

/// 서버 루프가 직접 처리하는(프론트로 위임하지 않는) 라우트의 스코프 분류.
/// 새 직접 라우트는 여기 분류를 추가해야 소스 스캔 테스트를 통과한다.
fn required_scope(method: &Method, url: &str) -> Option<RouteScope> {
    if let Some(route) = frontend_route(method, url) {
        return Some(route.scope);
    }
    match (method, url) {
        (&Method::Get, "/ping") => Some(RouteScope::Report),
        (&Method::Post, "/transcript") => Some(RouteScope::Control),
        // Managed Claude command bridge — 서버가 fenced report를 Host에 직접
        // 적용한다. frontend/HMR 상태는 durable ingress의 전제조건이 아니다.
        (&Method::Post, "/hooks/claude") => Some(RouteScope::Report),
        // 배포 체인의 웹뷰 리로드 — 프론트 상태와 무관하게 backend가 직접
        // location.reload를 주입한다(스테일 번들/half-boot도 복구된다).
        (&Method::Post, "/webview/reload") => Some(RouteScope::Control),
        // `dure client host key --wait`: the ask for a Host's key and what
        // Dure accepted for it, read from disk. It answers nothing.
        (&Method::Post, "/ssh/hosts/key/ask") => Some(RouteScope::Control),
        (&Method::Post, "/spawn/v2") => Some(RouteScope::Control),
        (&Method::Get, _) if url.starts_with("/spawn/") => Some(RouteScope::Control),
        // QA 라우트는 debug 빌드에만 존재하지만 분류는 항상 Control이다.
        (_, _) if url.starts_with("/qa/") => Some(RouteScope::Control),
        _ => None,
    }
}

#[tauri::command]
pub fn cli_request_claim(
    broker: State<'_, Arc<CliRequestBroker>>,
    req_id: String,
) -> Result<bool, String> {
    broker.claim(&req_id)
}

#[tauri::command]
pub fn cli_request_begin_decision(
    broker: State<'_, Arc<CliRequestBroker>>,
    req_id: String,
) -> Result<Option<u32>, String> {
    broker.begin_decision(&req_id)
}

#[tauri::command]
pub fn cli_request_complete(
    broker: State<'_, Arc<CliRequestBroker>>,
    req_id: String,
    result: Value,
) -> Result<(), String> {
    broker.complete(&req_id, result)
}

pub(crate) use crate::random_token::gen_token;

fn write_server_descriptor(dir: &Path, descriptor: &ServerDescriptor) -> std::io::Result<()> {
    let path = dir.join("server.json");
    let temporary_path = dir.join(format!(".server.json.{}.tmp", gen_token()?));
    let mut contents = serde_json::to_vec(descriptor).map_err(std::io::Error::other)?;
    contents.push(b'\n');
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary_path)?;
        file.write_all(&contents)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if path
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
            {
                return Err(std::io::Error::other(
                    "refusing to replace symlinked server descriptor",
                ));
            }
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        // Replaces an existing descriptor in one step on every platform, so a
        // reader never finds it missing.
        std::fs::rename(&temporary_path, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary_path);
    }
    result
}

/// 앱 시작 시 호출. 서버 스레드를 띄우고 현재 앱 채널의 server.json에
/// 인증 descriptor를 기록해 같은 채널의 CLI가 찾을 수 있게 한다.
pub fn start(
    app: AppHandle,
    broker: Arc<CliRequestBroker>,
    instance: &'static crate::app_instance::AppInstance,
) {
    let app_channel = instance.channel();
    let token = match gen_token() {
        Ok(token) => token,
        Err(error) => {
            eprintln!("could not generate Dure CLI server token: {error}");
            return;
        }
    };
    let report_token = match gen_token() {
        Ok(token) => token,
        Err(error) => {
            eprintln!("could not generate Dure CLI report token: {error}");
            return;
        }
    };
    let generation = match gen_token() {
        Ok(generation) => generation,
        Err(error) => {
            eprintln!("could not generate Dure app generation: {error}");
            return;
        }
    };
    let started_at_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());

    // 6767부터 빈 포트를 찾는다
    let mut server = None;
    let mut port = 0u16;
    let mut bind_error = None;
    for p in 6767..6787 {
        match LocalApiListener::bind(p) {
            Ok(s) => {
                server = Some(s);
                port = p;
                break;
            }
            Err(error) => bind_error = Some(error),
        }
    }
    let Some(mut server) = server else {
        if let Some(error) = bind_error {
            eprintln!("could not bind the Dure local API on 127.0.0.1:6767-6786: {error}");
        }
        return;
    };

    let mut descriptor = ServerDescriptor {
        app_instance_lock_version: crate::app_instance::LOCK_VERSION,
        schema_version: 1,
        api_version: CLI_API_VERSION,
        package_version: env!("CARGO_PKG_VERSION"),
        build_id: env!("DURE_BUILD_ID"),
        port,
        token: token.clone(),
        report_token: report_token.clone(),
        channel: app_channel.name.clone(),
        generation: generation.clone(),
        process_id: std::process::id(),
        started_at_unix_ms,
        capabilities: SERVER_CAPABILITIES,
        capability_features: SERVER_CAPABILITY_FEATURES,
        local_api: None,
    };
    if let Err(error) = write_server_descriptor(&app_channel.control_dir, &descriptor) {
        eprintln!("could not publish Dure CLI server descriptor: {error}");
        return;
    }
    let claude_publication = app
        .path()
        .resource_dir()
        .map_err(std::io::Error::other)
        .and_then(|resources| {
            let hmux_runtime =
                crate::hmux::resolve_runtime_executable(&app).map_err(std::io::Error::other)?;
            crate::managed_hooks::publish_claude_settings(
                &app_channel.control_dir,
                &resources,
                &hmux_runtime,
            )
        });
    if let Err(error) = claude_publication {
        // Other providers and all control routes remain usable. Managed
        // Claude launch checks the private file and fails before spawning.
        eprintln!("could not publish managed Claude hook settings: {error}");
    }
    let native = crate::managed_hooks::publish_native_runtimes(&app, &app_channel.control_dir);
    if let Err(error) = crate::managed_hooks::publish_provider_runtime_integrations(
        &app_channel.name,
        &app_channel.control_dir,
        native,
    ) {
        // Provider launch adapters fail closed when this token-free contract is
        // absent. Control and report routes remain available.
        eprintln!("could not publish managed provider runtime integrations: {error}");
    }

    let channel = app_channel.name.clone();
    let remote_receipt_waiters = Arc::new(tokio::sync::Semaphore::new(8));
    // Control routes can wait on the WebView for seconds, a pane operation for
    // minutes. They run one at a time, in arrival order, on their own thread.
    // The accept loop below only authenticates, rate-limits and answers the
    // reporting routes, none of which waits on the WebView, so an agent's hook
    // report or liveness check is never queued behind a pane request. While
    // both shared one thread, a busy WebView made the managed Claude hooks of
    // every session overrun their 2.4 s budget.
    let (control_sender, control_requests) = mpsc::channel::<tiny_http::Request>();
    let control_app = app.clone();
    let control_broker = Arc::clone(&broker);
    let control_waiters = Arc::clone(&remote_receipt_waiters);
    let control_thread = std::thread::Builder::new()
        .name("dure-cli-control".into())
        .spawn(move || {
            let (app, broker, remote_receipt_waiters) =
                (control_app, control_broker, control_waiters);
            for mut req in control_requests {
                let url = req.url().to_string();
                let method = req.method().clone();
                if method == Method::Post && url == "/transcript" {
                    let body = match read_json_body(&mut req) {
                        Ok(body) => body,
                        Err(error) => {
                            let _ = req.respond(json_response(
                                400,
                                serde_json::json!({
                                    "ok": false,
                                    "error": { "code": "invalid_request", "message": error }
                                }),
                            ));
                            continue;
                        }
                    };
                    let provider = body.get("provider").and_then(Value::as_str);
                    let conversation_id = body.get("conversationId").and_then(Value::as_str);
                    let response = match (provider, conversation_id) {
                        (Some(provider), Some(conversation_id)) => {
                            match crate::conv::transcript_global(provider, conversation_id) {
                                Ok(transcript) => json_response(
                                    200,
                                    serde_json::json!({ "ok": true, "transcript": transcript }),
                                ),
                                Err(error) => json_response(
                                    409,
                                    serde_json::json!({
                                        "ok": false,
                                        "error": {
                                            "code": "provider_transcript_unavailable",
                                            "message": error
                                        }
                                    }),
                                ),
                            }
                        }
                        _ => json_response(
                            400,
                            serde_json::json!({
                                "ok": false,
                                "error": {
                                    "code": "invalid_request",
                                    "message": "provider and conversationId are required"
                                }
                            }),
                        ),
                    };
                    let _ = req.respond(response);
                    continue;
                }

                // 배포 체인의 웹뷰 리로드 — 재기동 직후 웹뷰가 옛 번들(캐시·
                // 재시작 경합)로 붙는 version-skew를 backend에서 직접 푼다.
                // eval 주입이라 프론트가 half-boot 상태여도 동작한다.
                if method == Method::Post && url == "/webview/reload" {
                    let mut reloaded: Vec<String> = Vec::new();
                    for (label, window) in app.webview_windows() {
                        if window.eval("window.location.reload()").is_ok() {
                            reloaded.push(label);
                        }
                    }
                    let _ = req.respond(json_response(
                        200,
                        serde_json::json!({ "ok": true, "reloaded": reloaded }),
                    ));
                    continue;
                }

                if method == Method::Post && url == "/ssh/hosts/key/ask" {
                    let response = match read_json_body(&mut req) {
                        Ok(body) => host_key_answer(&body),
                        Err(error) => json_response(
                            400,
                            serde_json::json!({
                                "ok": false,
                                "error": { "code": "invalid_request", "message": error }
                            }),
                        ),
                    };
                    let _ = req.respond(response);
                    continue;
                }

                // Spawn saga 조회 — 디스크 직독이라 webview 생존과 무관하게 동작한다.
                if method == Method::Get && url.starts_with("/spawn/") {
                    let rest = &url["/spawn/".len()..];
                    let response = if let Some(id) = rest.strip_suffix("/journal") {
                        match crate::spawn::journal_for_server(id) {
                            Ok(raw) => Response::from_data(raw.into_bytes())
                                .with_status_code(200)
                                .with_header(
                                    Header::from_bytes(&b"Content-Type"[..], &b"application/jsonl"[..])
                                        .expect("static response header is valid"),
                                ),
                            Err(error) => json_response(
                                404,
                                serde_json::json!({
                                    "ok": false,
                                    "error": { "code": "not_found", "message": error }
                                }),
                            ),
                        }
                    } else {
                        match crate::spawn::receipt_for_server(rest) {
                            Ok(receipt) => json_response(
                                200,
                                serde_json::json!({ "ok": true, "receipt": receipt }),
                            ),
                            Err(error) => json_response(
                                404,
                                serde_json::json!({
                                    "ok": false,
                                    "error": { "code": "not_found", "message": error }
                                }),
                            ),
                        }
                    };
                    let _ = req.respond(response);
                    continue;
                }

                // POST /spawn/v2 — saga를 journal에 먼저 만들고(또는 재개 대상을 확인하고)
                // 실행은 프론트 오케스트레이터에 위임한다. 응답은 202 {receiptId} 즉시.
                if method == Method::Post && url == "/spawn/v2" {
                    let params = match read_json_body(&mut req) {
                        Ok(params) => params,
                        Err(error) => {
                            let _ = req.respond(json_response(
                                400,
                                serde_json::json!({
                                    "ok": false,
                                    "error": { "code": "invalid_request", "message": error }
                                }),
                            ));
                            continue;
                        }
                    };
                    let resume_id = params
                        .get("receiptId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let receipt_id = if let Some(id) = resume_id {
                        // 명시적 재개: 기존 receipt가 있어야 하고, terminal이면 재개 불가
                        match crate::spawn::receipt_for_server(&id) {
                            Ok(receipt) => {
                                let state = receipt
                                    .get("state")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default();
                                if state == "succeeded" || state == "compensated" {
                                    let _ = req.respond(json_response(
                                        409,
                                        serde_json::json!({
                                            "ok": false,
                                            "error": {
                                                "code": "saga_terminal",
                                                "message": format!("saga is already {state}")
                                            },
                                            "receipt": receipt
                                        }),
                                    ));
                                    continue;
                                }
                                id
                            }
                            Err(error) => {
                                let _ = req.respond(json_response(
                                    404,
                                    serde_json::json!({
                                        "ok": false,
                                        "error": { "code": "not_found", "message": error }
                                    }),
                                ));
                                continue;
                            }
                        }
                    } else {
                        let idempotency_key = params
                            .get("idempotencyKey")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        match crate::spawn::spawn_saga_create(params.clone(), idempotency_key) {
                            Ok(created) => {
                                if created["existing"] == Value::Bool(true) {
                                    // 같은 idempotencyKey — 기존 saga를 중복 실행하지 않는다
                                    let _ = req.respond(json_response(
                                        200,
                                        serde_json::json!({
                                            "ok": true,
                                            "existing": true,
                                            "receiptId": created["receiptId"],
                                            "receipt": created["receipt"]
                                        }),
                                    ));
                                    continue;
                                }
                                created
                                    .get("receiptId")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string()
                            }
                            Err(error) => {
                                let _ = req.respond(json_response(
                                    500,
                                    serde_json::json!({
                                        "ok": false,
                                        "error": { "code": "journal_unavailable", "message": error }
                                    }),
                                ));
                                continue;
                            }
                        }
                    };
                    let Some(window) = app.get_webview_window("main") else {
                        // journal은 남아 있으므로 나중에 receiptId로 재개 가능하다
                        let _ = req.respond(json_response(
                            503,
                            serde_json::json!({
                                "ok": false,
                                "receiptId": receipt_id,
                                "error": {
                                    "code": "frontend_unavailable",
                                    "message": "Dure window is unavailable; resume later with receiptId"
                                }
                            }),
                        ));
                        continue;
                    };
                    let mut forwarded = params.clone();
                    if let Some(object) = forwarded.as_object_mut() {
                        object.insert("receiptId".into(), serde_json::json!(receipt_id));
                    }
                    let req_id = receipt_id.clone();
                    if let Err(error) = window.emit(
                        "cli:request",
                        serde_json::json!({
                            "reqId": req_id,
                            "action": "spawn.v2",
                            "params": forwarded
                        }),
                    ) {
                        let _ = req.respond(json_response(
                            503,
                            serde_json::json!({
                                "ok": false,
                                "receiptId": receipt_id,
                                "error": {
                                    "code": "frontend_unavailable",
                                    "message": format!(
                                        "could not deliver spawn to frontend: {error}; resume later with receiptId"
                                    )
                                }
                            }),
                        ));
                        continue;
                    }
                    let _ = req.respond(json_response(
                        202,
                        serde_json::json!({ "ok": true, "receiptId": receipt_id }),
                    ));
                    continue;
                }

                #[cfg(debug_assertions)]
                if let Some(response) = handle_qa_request(&app, &method, &url, &mut req) {
                    let (status, value) = match response {
                        Ok(value) => (200, value),
                        Err(error) => (
                            409,
                            serde_json::json!({
                                "ok": false,
                                "error": { "code": "qa_request_failed", "message": error }
                            }),
                        ),
                    };
                    let _ = req.respond(json_response(status, value));
                    continue;
                }

                // POST actions are handled by the frontend, where DockView and the
                // application store live.
                if let Some(route) = frontend_route(&method, &url) {
                    serve_frontend_route(req, route, &url, &app, &broker, &remote_receipt_waiters);
                    continue;
                }

                let _ = req.respond(json_response(
                    404,
                    serde_json::json!({
                        "ok": false,
                        "error": { "code": "not_found", "message": "route not found" }
                    }),
                ));
            }
        });
    if let Err(error) = control_thread {
        eprintln!("could not start the Dure CLI control thread: {error}");
        return;
    }
    let claude_reports = claude_hook_report_queue(&app);
    let control_dir = app_channel.control_dir.clone();
    std::thread::spawn(move || {
        // Report-token rate limit: a runaway hook cannot flood the server
        // thread or the webview event channel. The cap only protects the
        // socket and the event channel, so it is generous: prompts sent to N
        // agents at once are a normal burst of `/hooks/claude` reports, and a
        // hook swallows failures, so a dropped Stop report would leave a stale
        // working state. The server loop is single-threaded, so local state
        // is enough.
        const REPORT_RATE_WINDOW: Duration = Duration::from_secs(1);
        const REPORT_RATE_MAX: u32 = 60;
        let mut report_window_start = std::time::Instant::now();
        let mut report_window_count = 0u32;
        while let Some(req) = server.next() {
            let control_header = format!("Bearer {token}");
            let report_header = format!("Bearer {report_token}");
            let presented = req.headers().iter().find_map(|h| {
                if !h.field.equiv("Authorization") {
                    return None;
                }
                if h.value.as_str() == control_header {
                    Some(RouteScope::Control)
                } else if h.value.as_str() == report_header {
                    Some(RouteScope::Report)
                } else {
                    None
                }
            });
            let Some(presented) = presented else {
                let _ = req.respond(json_response(
                    401,
                    serde_json::json!({
                        "ok": false,
                        "error": { "code": "unauthorized", "message": "invalid bearer token" }
                    }),
                ));
                continue;
            };
            let url = req.url().to_string();
            let method = req.method().clone();

            let scope = required_scope(&method, url.split('?').next().unwrap_or(&url));
            match scope {
                // fail-closed: 미분류 라우트는 어떤 핸들러에도 닿기 전에
                // 404다 — 분류 없이 추가된 직접 핸들러가 report 토큰으로
                // 열리는 사고를 소스 스캔 테스트에만 의존하지 않고 막는다.
                None => {
                    let _ = req.respond(json_response(
                        404,
                        serde_json::json!({
                            "ok": false,
                            "error": { "code": "not_found", "message": "route not found" }
                        }),
                    ));
                    continue;
                }
                Some(RouteScope::Control) if presented == RouteScope::Report => {
                    let _ = req.respond(json_response(
                        403,
                        serde_json::json!({
                            "ok": false,
                            "error": {
                                "code": "insufficient_scope",
                                "message": "this route requires the control token; the report token only covers reporting routes"
                            }
                        }),
                    ));
                    continue;
                }
                // 한도는 report "토큰"의 트래픽에만 적용한다 — 라우트 기준으로
                // 세면 report 폭주가 control 토큰의 /ping 생존 확인까지 429로
                // 굶긴다(QA 하네스는 ping 실패를 서버 미기동으로 오판한다).
                Some(RouteScope::Report) if presented == RouteScope::Report => {
                    if report_window_start.elapsed() > REPORT_RATE_WINDOW {
                        report_window_start = std::time::Instant::now();
                        report_window_count = 0;
                    }
                    report_window_count += 1;
                    if report_window_count > REPORT_RATE_MAX {
                        let response = json_response(
                            429,
                            serde_json::json!({
                                "ok": false,
                                "error": {
                                    "code": "rate_limited",
                                    "message": "too many reporting requests; retry later"
                                }
                            }),
                        )
                        .with_header(
                            Header::from_bytes(&b"Retry-After"[..], &b"1"[..])
                                .expect("static response header is valid"),
                        );
                        let _ = req.respond(response);
                        continue;
                    }
                }
                // control 토큰은 한도 없이 통과(브로커 receipt 대기가 자연
                // backpressure) — report 라우트 포함.
                Some(_) => {}
            }

            if scope == Some(RouteScope::Control) {
                if let Err(mpsc::SendError(req)) = control_sender.send(req) {
                    let _ = req.respond(json_response(
                        503,
                        serde_json::json!({
                            "ok": false,
                            "error": {
                                "code": "control_unavailable",
                                "message": "Dure is not accepting control requests"
                            }
                        }),
                    ));
                }
                continue;
            }

            if method == Method::Get && url == "/ping" {
                let _ = req.respond(json_response(
                    200,
                    serde_json::json!({
                        "ok": true,
                        "apiVersion": CLI_API_VERSION,
                        "packageVersion": env!("CARGO_PKG_VERSION"),
                        "buildId": env!("DURE_BUILD_ID"),
                        "channel": channel.as_str(),
                        "generation": generation.as_str(),
                        "processId": std::process::id(),
                        "startedAtUnixMs": started_at_unix_ms,
                        "capabilities": SERVER_CAPABILITIES,
                        "capabilityFeatures": SERVER_CAPABILITY_FEATURES,
                        "localApi": server.health(),
                    }),
                ));
                continue;
            }

            if method == Method::Post && url == "/hooks/claude" {
                serve_claude_hook(req, &claude_reports);
                continue;
            }

            if let Some(route) = frontend_route(&method, &url) {
                serve_frontend_route(req, route, &url, &app, &broker, &remote_receipt_waiters);
                continue;
            }

            let _ = req.respond(json_response(
                404,
                serde_json::json!({
                    "ok": false,
                    "error": { "code": "not_found", "message": "route not found" }
                }),
            ));
        }
        // The listener gave up. Say so in the descriptor, where a CLI that can
        // no longer reach the app looks.
        server.publish_failure(|health| {
            descriptor.local_api = Some(health.clone());
            write_server_descriptor(&control_dir, &descriptor)
        });
        // Keep the published address reserved until the app exits, so no other
        // process can take the port and receive the CLI's bearer tokens.
        std::mem::forget(server);
    });
}

type ClaudeHookReportQueue = ordered_reports::OrderedReports<
    managed_claude::HostSession,
    managed_claude::ForwardedClaudeHook,
>;

fn claude_hook_report_queue(app: &AppHandle) -> Arc<ClaudeHookReportQueue> {
    let app = app.clone();
    ordered_reports::OrderedReports::new(
        managed_claude::ForwardedClaudeHook::host_session,
        move |hook| forward_claude_hook(&app, hook),
    )
}

/// Managed Claude command hook. Only a bridge that confirmed the exact
/// channel and generation with `/ping` arrives here. A report the app can
/// read and normalize is answered `202 accepted` as soon as it is queued for
/// the Host; a malformed one is still refused here, where the hook sees it.
fn serve_claude_hook(mut req: tiny_http::Request, reports: &Arc<ClaudeHookReportQueue>) {
    let body = match read_json_body(&mut req) {
        Ok(body) => body,
        Err(error) => {
            let _ = req.respond(json_response(
                400,
                serde_json::json!({
                    "ok": false,
                    "error": { "code": "invalid_request", "message": error }
                }),
            ));
            return;
        }
    };
    let report = match managed_claude::forwarded_hook(body, |name| request_header(&req, name)) {
        Ok(report) => report,
        Err(error) => {
            let _ = req.respond(json_response(
                400,
                serde_json::json!({
                    "ok": false,
                    "error": { "code": "invalid_hook_report", "message": error }
                }),
            ));
            return;
        }
    };
    let response = match reports.push(report) {
        Ok(()) => json_response(202, serde_json::json!({ "ok": true, "accepted": true })),
        Err(refusal) => json_response(
            503,
            serde_json::json!({
                "ok": false,
                "error": {
                    "code": refusal.code(),
                    "message": "the report could not be queued for its Host"
                }
            }),
        ),
    };
    let _ = req.respond(response);
}

/// Hand one event to the state-report broker of this app's runtime, which
/// decides it with the provider-owned rules, as it does for hooks that report
/// to it themselves. The hook has already been answered, so a refusal is
/// recorded here.
fn forward_claude_hook(app: &AppHandle, hook: managed_claude::ForwardedClaudeHook) {
    let runtime = match crate::hmux::resolve_runtime_executable(app) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("managed Claude hook report was not forwarded: {error}");
            return;
        }
    };
    let Some(directory) = runtime.parent().map(Path::to_path_buf) else {
        return;
    };
    match hmux_client::ManagedClaudeHookReporter::new(&runtime, directory).report(
        hook.fence,
        hook.event,
        hook.source_sequence,
        hook.announced_by_process,
    ) {
        Ok(_receipt) => {
            #[cfg(debug_assertions)]
            eprintln!("managed Claude hook forwarded: outcome={:?}", _receipt.outcome);
        }
        Err(error) => eprintln!(
            "managed Claude hook report was not applied: {}: {error}",
            error.code()
        ),
    }
}

/// Delegates one route to the frontend, where DockView and the application
/// store live, and answers with its receipt when the route waits for one.
fn serve_frontend_route(
    mut req: tiny_http::Request,
    route: &'static FrontendRoute,
    url: &str,
    app: &AppHandle,
    broker: &Arc<CliRequestBroker>,
    remote_receipt_waiters: &Arc<tokio::sync::Semaphore>,
) {
    let (action, waits_for_receipt) = (route.action, route.waits_for_receipt);
    let remote_receipt_permit = if waits_on_remote_host(action) {
        match remote_receipt_waiters.clone().try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => {
                let _ = req.respond(json_response(503, remote_receipt_busy(action)));
                return;
            }
        }
    } else {
        None
    };
    let params = match read_json_body(&mut req) {
        Ok(params) => params,
        Err(error) => {
            let _ = req.respond(json_response(
                400,
                serde_json::json!({
                    "ok": false,
                    "error": { "code": "invalid_request", "message": error }
                }),
            ));
            return;
        }
    };
    if route.destructive && params.get("confirm").and_then(Value::as_bool) != Some(true) {
        let _ = req.respond(json_response(
            428,
            serde_json::json!({
                "ok": false,
                "error": {
                    "code": "confirmation_required",
                    "message": format!(
                        "{url} is destructive; pass \"confirm\": true to proceed"
                    )
                }
            }),
        ));
        return;
    }
    // Every frontend route uses the same explicit WebView target.
    // Keeping a second action allowlist here made valid targets
    // silently fall back to `main` when a route was omitted.
    let window_label = match frontend_window_label(&params) {
        Ok(label) => label,
        Err(()) => {
            let _ = req.respond(json_response(
                400,
                serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "invalid_request",
                        "message": "windowLabel is invalid"
                    }
                }),
            ));
            return;
        }
    };
    if window_label == crate::full_window::MAIN_WINDOW_LABEL {
        if let Some(answer) = app
            .state::<launch_queries::Published>()
            .answer(action, &params)
        {
            answer.respond(app, req, remote_receipt_waiters);
            return;
        }
    }
    let replayable_request = match replayable_frontend_request(action, &params) {
        Ok(request) => request,
        Err(error) => {
            let _ = req.respond(json_response(
                400,
                serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "invalid_request",
                        "message": error
                    }
                }),
            ));
            return;
        }
    };
    let replayable = replayable_request.is_some();
    let req_id = match replayable_request.as_ref() {
        Some((request_id, _)) => request_id.clone(),
        None => match gen_token() {
            Ok(request_id) => request_id,
            Err(error) => {
                let _ = req.respond(json_response(
                    500,
                    serde_json::json!({
                        "ok": false,
                        "error": {
                            "code": "request_id_unavailable",
                            "message": format!("could not generate request id: {error}")
                        }
                    }),
                ));
                return;
            }
        },
    };
    let (receiver, dispatch) = if waits_for_receipt {
        let registration = match replayable_request {
            Some((_, identity)) => broker.register_with_identity(req_id.clone(), Some(identity)),
            None if action == "hmux.remote-shell" => broker.register_remote_shell(req_id.clone()),
            None => broker
                .register(req_id.clone())
                .map(|receiver| CliRequestRegistration {
                    receiver,
                    dispatch: true,
                }),
        };
        match registration {
            Ok(registration) => (Some(registration.receiver), registration.dispatch),
            Err(error) => {
                let conflict = error == CliRequestRegistrationError::IdentityConflict;
                let _ = req.respond(json_response(
                    if conflict { 409 } else { 500 },
                    serde_json::json!({
                        "ok": false,
                        "error": {
                            "code": if conflict {
                                "idempotency_conflict"
                            } else {
                                "broker_unavailable"
                            },
                            "message": error.to_string()
                        }
                    }),
                ));
                return;
            }
        }
    } else {
        (None, true)
    };
    let window_label = delivering_window_label(
        action,
        &params,
        window_label,
        |label| app.get_webview_window(label).is_some(),
        || {
            app.try_state::<crate::full_window::FullWindows>()
                .and_then(|full_windows| full_windows.any_open())
        },
    );
    if dispatch {
        let Some(layout_coordinator) = app.get_webview_window(&window_label) else {
            broker.cancel(&req_id);
            let _ = req.respond(json_response(
                503,
                serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "frontend_unavailable",
                        "message": format!(
                            "Dure window {window_label} is unavailable"
                        )
                    }
                }),
            ));
            return;
        };
        if let Err(error) = layout_coordinator.emit(
            "cli:request",
            serde_json::json!({
                "reqId": req_id,
                "action": action,
                "params": params
            }),
        ) {
            broker.cancel(&req_id);
            let _ = req.respond(json_response(
                500,
                serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "frontend_unavailable",
                        "message": format!(
                            "could not deliver request to Dure frontend: {error}"
                        )
                    }
                }),
            ));
            return;
        }
    }
    if let Some(receiver) = receiver {
        if let Some(permit) = remote_receipt_permit {
            if let Err(error) = dispatch_frontend_receipt(
                req,
                broker.clone(),
                req_id.clone(),
                action,
                receiver,
                permit,
            ) {
                broker.cancel(&req_id);
                eprintln!("could not start remote receipt worker: {error}");
            }
        } else {
            let response = wait_for_frontend_receipt(broker, &req_id, action, replayable, receiver);
            let _ = req.respond(response);
        }
    } else {
        let _ = req.respond(json_response(
            202,
            serde_json::json!({ "accepted": true, "reqId": req_id }),
        ));
    }
}

#[cfg(debug_assertions)]
fn handle_qa_request(
    app: &AppHandle,
    method: &Method,
    url: &str,
    req: &mut tiny_http::Request,
) -> Option<Result<Value, String>> {
    use crate::qa::{
        TerminalResizeScreenModel, WindowFocusProfile, WindowFocusQa, WindowPresentation,
        WindowRole, WindowSize,
    };

    let state = app.state::<WindowFocusQa>();
    match (method, url.split('?').next().unwrap_or(url)) {
        (&Method::Post, "/qa/hmux/runtime/prepare") => Some(state.prepare_runtime(app)),
        (&Method::Get, "/qa/hmux/window-focus/controller-ready") => {
            Some(state.controller_page_status(app))
        }
        (&Method::Post, "/qa/hmux/window-focus/start") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let profile = body
                    .get("profile")
                    .cloned()
                    .map(serde_json::from_value::<WindowFocusProfile>)
                    .transpose()
                    .map_err(|_| {
                        "start profile must be smoke, background, soak, scrollback, large_view, or external_input"
                            .to_string()
                    })?
                    .unwrap_or_default();
                let provider = body
                    .get("provider")
                    .map(|provider| {
                        provider
                            .as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| "start provider must be a string".to_string())
                    })
                    .transpose()?;
                let screen_model = body
                    .get("screenModel")
                    .cloned()
                    .map(serde_json::from_value::<TerminalResizeScreenModel>)
                    .transpose()
                    .map_err(|_| {
                        "start screenModel must be alternate or normal".to_string()
                    })?;
                let proof = body
                    .get("proof")
                    .map(|proof| {
                        proof
                            .as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| "start proof must be a string".to_string())
                    })
                    .transpose()?;
                state.start(app, profile, proof, provider, screen_model)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/abort") => Some(state.abort_active(app)),
        (&Method::Get, "/qa/hmux/window-focus/status") => {
            let proof = query_parameter(url, "proof")
                .ok_or_else(|| "status requires a proof query parameter".to_string());
            Some(proof.and_then(|proof| state.status(app, proof)))
        }
        (&Method::Get, "/qa/hmux/window-focus/snapshot") => {
            let proof = query_parameter(url, "proof")
                .ok_or_else(|| "snapshot requires a proof query parameter".to_string());
            Some(proof.and_then(|proof| state.snapshot_evidence(app, proof)))
        }
        (&Method::Post, "/qa/hmux/window-focus/step") => Some(window_focus_qa::step(app, req)),
        (&Method::Post, "/qa/hmux/window-focus/scroll-rows") => {
            Some(window_focus_qa::scroll_rows(app, req))
        }
        (&Method::Post, "/qa/hmux/window-focus/focus") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "focus requires proof".to_string())?;
                let role = serde_json::from_value::<WindowRole>(
                    body.get("window")
                        .cloned()
                        .ok_or_else(|| "focus requires window".to_string())?,
                )
                .map_err(|_| "focus window must be a or b".to_string())?;
                state.focus(app, proof, role)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/release-control") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "controller release requires proof".to_string())?;
                let role = serde_json::from_value::<WindowRole>(
                    body.get("window")
                        .cloned()
                        .ok_or_else(|| "controller release requires window".to_string())?,
                )
                .map_err(|_| "controller release window must be a or b".to_string())?;
                state.release_control(app, proof, role)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/inject") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "inject requires proof".to_string())?;
                state.inject(app, proof)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/presentation") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "presentation requires proof".to_string())?;
                let presentation = serde_json::from_value::<WindowPresentation>(
                    body.get("presentation")
                        .cloned()
                        .ok_or_else(|| "presentation requires a state".to_string())?,
                )
                .map_err(|_| {
                    "presentation state must be visible, minimized, or hidden".to_string()
                })?;
                state.set_presentation(app, proof, presentation)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/resize") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "resize requires proof".to_string())?;
                let role = serde_json::from_value::<WindowRole>(
                    body.get("window")
                        .cloned()
                        .ok_or_else(|| "resize requires window".to_string())?,
                )
                .map_err(|_| "resize window must be a or b".to_string())?;
                let size = serde_json::from_value::<WindowSize>(
                    body.get("size")
                        .cloned()
                        .ok_or_else(|| "resize requires size".to_string())?,
                )
                .map_err(|_| "resize size must be compact or wide".to_string())?;
                state.resize_window(app, proof, role, size)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/close") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "close requires proof".to_string())?;
                let role = serde_json::from_value::<WindowRole>(
                    body.get("window")
                        .cloned()
                        .ok_or_else(|| "close requires window".to_string())?,
                )
                .map_err(|_| "close window must be a or b".to_string())?;
                state.close_window(app, proof, role)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/open-large-view") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "large-view open requires proof".to_string())?;
                state.open_large_view_window(app, proof)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/resize-render/activate") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "resize render activation requires proof".to_string())?;
                state.activate_resize_render(app, proof)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/restart") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "restart requires proof".to_string())?;
                let role = serde_json::from_value::<WindowRole>(
                    body.get("window")
                        .cloned()
                        .ok_or_else(|| "restart requires window".to_string())?,
                )
                .map_err(|_| "restart window must be a or b".to_string())?;
                state.restart_webview(app, proof, role)
            }))
        }
        (&Method::Post, "/qa/hmux/window-focus/finish") => {
            let body = read_json_body(req);
            Some(body.and_then(|body| {
                let proof = body
                    .get("proof")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "finish requires proof".to_string())?;
                state.finish(app, proof)
            }))
        }
        _ => None,
    }
}

#[cfg(debug_assertions)]
fn query_parameter<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    url.split_once('?')?.1.split('&').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key == name && !value.is_empty()).then_some(value)
    })
}

fn read_json_body(req: &mut tiny_http::Request) -> Result<Value, String> {
    let mut body = Vec::new();
    req.as_reader()
        .take(MAX_REQUEST_BODY_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|error| format!("could not read request body: {error}"))?;
    if body.len() as u64 > MAX_REQUEST_BODY_BYTES {
        return Err("request body exceeds 64 KiB".into());
    }
    serde_json::from_slice(&body)
        .map_err(|error| format!("request body is not valid JSON: {error}"))
}

/// `POST /ssh/hosts/key/ask`: the ask for the key of the Host `hostId`, or
/// the card under `name` the wait follows, and the keys Dure accepted for
/// either, as `dure client host key --wait` polls them.
fn host_key_answer(body: &Value) -> Response<std::io::Cursor<Vec<u8>>> {
    host_key_answer_in(crate::ssh::accepted::DureKeys::of_user(), body)
}

fn host_key_answer_in(
    keys: Option<crate::ssh::accepted::DureKeys>,
    body: &Value,
) -> Response<std::io::Cursor<Vec<u8>>> {
    let Some(host_id) = body
        .get("hostId")
        .and_then(Value::as_str)
        .filter(|id| crate::ssh::accepted::valid_host_id(id))
    else {
        return json_response(
            400,
            serde_json::json!({
                "ok": false,
                "error": { "code": "invalid_request", "message": "hostId must be an SSH Host ID" }
            }),
        );
    };
    let name = match body.get("name") {
        None => None,
        Some(name) => match name.as_str().filter(|name| crate::ssh::accepted::asks::askable_name(name)) {
            Some(name) => Some(name),
            None => {
                return json_response(
                    400,
                    serde_json::json!({
                        "ok": false,
                        "error": { "code": "invalid_request", "message": "name must be a known_hosts name Dure asks under" }
                    }),
                )
            }
        },
    };
    let answer = match keys {
        Some(keys) => keys.key_answer(host_id, name),
        None => Ok(crate::ssh::accepted::asks::HostKeyAnswer {
            ask: None,
            accepted: Vec::new(),
        }),
    };
    match answer {
        Ok(answer) => json_response(
            200,
            serde_json::json!({
                "ok": true,
                "hostId": host_id,
                "ask": answer.ask,
                "accepted": answer.accepted,
            }),
        ),
        Err(error) => json_response(
            409,
            serde_json::json!({
                "ok": false,
                "error": { "code": "ssh_host_key_asks_unreadable", "message": error }
            }),
        ),
    }
}

fn request_header(req: &tiny_http::Request, name: &str) -> Option<String> {
    req.headers()
        .iter()
        .find(|header| header.field.to_string().eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str().trim().to_string())
        .filter(|value| !value.is_empty() && value.len() <= 256)
}

fn json_response(status: u16, value: Value) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec()))
        .with_status_code(status)
        .with_header(
            Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                .expect("static response header is valid"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_delivers_one_correlated_result() {
        let broker = CliRequestBroker::default();
        let receiver = broker.register("request-1".into()).unwrap();

        assert!(broker.claim("request-1").unwrap());
        broker
            .complete("request-1", serde_json::json!({ "ok": true }))
            .unwrap();

        assert_eq!(
            receiver.recv_timeout(Duration::from_millis(50)).unwrap()["ok"],
            true
        );
        assert!(broker.complete("request-1", Value::Null).is_err());
    }

    #[test]
    fn replayable_input_claims_once_and_replays_one_late_completion() {
        let broker = CliRequestBroker::default();
        let identity = serde_json::json!({
            "action": "hmux.input",
            "params": {
                "name": "session-1",
                "text": "status",
                "enter": true,
                "idempotencyKey": "send-1"
            }
        });
        let first = broker
            .register_with_identity("input_send-1".into(), Some(identity.clone()))
            .unwrap();
        assert!(first.dispatch);
        assert!(broker.claim("input_send-1").unwrap());
        drop(first.receiver);

        let retry = broker
            .register_with_identity("input_send-1".into(), Some(identity.clone()))
            .unwrap();
        assert!(!retry.dispatch);
        assert!(!broker.claim("input_send-1").unwrap());
        let result = serde_json::json!({
            "ok": true,
            "input": { "receipt": { "requestId": "controller-input-1" } }
        });
        broker.complete("input_send-1", result.clone()).unwrap();
        assert_eq!(retry.receiver.recv().unwrap(), result);

        let completed_retry = broker
            .register_with_identity("input_send-1".into(), Some(identity))
            .unwrap();
        assert!(!completed_retry.dispatch);
        assert_eq!(completed_retry.receiver.recv().unwrap(), result);
        assert!(!broker.claim("input_send-1").unwrap());
    }

    #[test]
    fn replayable_input_keeps_late_completion_after_all_callers_disconnect() {
        let broker = CliRequestBroker::default();
        let identity = serde_json::json!({
            "action": "hmux.input",
            "params": {
                "name": "session-1",
                "text": "status",
                "enter": true,
                "idempotencyKey": "send-after-disconnect"
            }
        });
        let first = broker
            .register_with_identity("input_send-after-disconnect".into(), Some(identity.clone()))
            .unwrap();
        assert!(broker.claim("input_send-after-disconnect").unwrap());
        drop(first.receiver);

        let result = serde_json::json!({
            "ok": true,
            "input": { "receipt": { "requestId": "controller-input-late" } }
        });
        broker
            .complete("input_send-after-disconnect", result.clone())
            .unwrap();

        let retry = broker
            .register_with_identity("input_send-after-disconnect".into(), Some(identity))
            .unwrap();
        assert!(!retry.dispatch);
        assert_eq!(retry.receiver.recv().unwrap(), result);
    }

    #[test]
    fn replayable_input_rejects_idempotency_identity_conflicts() {
        let broker = CliRequestBroker::default();
        let first = serde_json::json!({ "text": "first" });
        let second = serde_json::json!({ "text": "second" });

        broker
            .register_with_identity("input_send-1".into(), Some(first))
            .unwrap();
        assert!(broker
            .register_with_identity("input_send-1".into(), Some(second))
            .is_err());
    }

    #[test]
    fn input_idempotency_key_is_validated_and_correlated() {
        let params = serde_json::json!({
            "name": "session-1",
            "text": "status",
            "idempotencyKey": "8d42e80a-7b15-4ef6-a624-5d58f6d5d463"
        });
        let (request_id, identity) = replayable_frontend_request("hmux.input", &params)
            .unwrap()
            .unwrap();

        assert_eq!(request_id, "input_8d42e80a-7b15-4ef6-a624-5d58f6d5d463");
        assert_eq!(identity["action"], "hmux.input");
        assert_eq!(identity["params"], params);
        let reuse = serde_json::json!({
            "project": "Dure",
            "name": "cleaner",
            "idempotencyKey": "reuse-cleaner-1"
        });
        let (request_id, identity) = replayable_frontend_request("agent.reuse", &reuse)
            .unwrap()
            .unwrap();
        assert_eq!(request_id, "agent_reuse_reuse-cleaner-1");
        assert_eq!(identity["action"], "agent.reuse");
        assert_eq!(identity["params"], reuse);
        assert!(replayable_frontend_request(
            "hmux.input",
            &serde_json::json!({ "idempotencyKey": "bad key" })
        )
        .is_err());
        assert!(replayable_frontend_request("hmux.input", &Value::Null)
            .unwrap()
            .is_none());
    }

    #[test]
    fn standalone_attach_is_a_correlated_frontend_action() {
        assert_eq!(
            frontend_action(&Method::Post, "/space/activate"),
            Some(("space.activate", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/desktop/activate"),
            Some(("desktop.activate", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/desktop/activate"), None);
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/attach"),
            Some(("hmux.attach", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/hmux/attach"), None);
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/upgrade"),
            Some(("hmux.upgrade", true))
        );
        // Legacy terminal adoption was retired with the legacy PTY runtime;
        // no window answers it, so the route must not wait for a claim.
        assert_eq!(frontend_action(&Method::Post, "/hmux/adopt"), None);
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/rehost"),
            Some(("hmux.rehost", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/convert"),
            Some(("hmux.convert", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/stop"),
            Some(("hmux.stop", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/cleanup-exited"),
            Some(("hmux.cleanup-exited", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/input"),
            Some(("hmux.input", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/hmux/remote-shell"),
            Some(("hmux.remote-shell", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/hmux/input"), None);
        assert_eq!(frontend_action(&Method::Get, "/hmux/remote-shell"), None);
    }

    #[test]
    fn managed_rehost_keeps_its_claim_through_inspection_and_replacement() {
        assert_eq!(
            claimed_request_timeout("hmux.rehost"),
            HMUX_REHOST_CLAIMED_REQUEST_TIMEOUT
        );
        assert!(claimed_request_timeout("hmux.rehost") > REQUEST_TIMEOUT);
    }

    #[test]
    fn agent_presentations_keep_their_claim_through_pane_acknowledgement() {
        assert_eq!(
            claimed_request_timeout("hmux.attach"),
            PANE_OPERATION_CLAIMED_REQUEST_TIMEOUT
        );
        assert_eq!(
            claimed_request_timeout("agent.present"),
            PANE_OPERATION_CLAIMED_REQUEST_TIMEOUT
        );
        assert!(claimed_request_timeout("hmux.attach") > Duration::from_secs(10));
    }

    #[test]
    fn pane_actions_keep_their_claim_through_runtime_transitions() {
        assert_eq!(
            claimed_request_timeout("pane.act"),
            PANE_OPERATION_CLAIMED_REQUEST_TIMEOUT
        );
        assert_eq!(
            claimed_request_timeout("pane.move"),
            PANE_OPERATION_CLAIMED_REQUEST_TIMEOUT
        );
        assert_eq!(
            frontend_action(&Method::Post, "/pane/move"),
            Some(("pane.move", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/pane/move"), None);
    }

    #[test]
    fn pane_close_is_a_correlated_frontend_action() {
        assert_eq!(
            frontend_action(&Method::Post, "/pane/close"),
            Some(("pane.close", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/pane/close"), None);
    }

    #[test]
    fn ssh_host_add_uses_authenticated_correlated_app_control() {
        assert_eq!(
            frontend_action(&Method::Post, "/ssh/hosts/add"),
            Some(("ssh.host.add", true))
        );
        assert_eq!(
            required_scope(&Method::Post, "/ssh/hosts/add"),
            Some(RouteScope::Control)
        );
        assert_eq!(frontend_action(&Method::Get, "/ssh/hosts/add"), None);
    }

    #[test]
    fn ssh_host_get_is_an_authenticated_correlated_read() {
        assert_eq!(
            frontend_action(&Method::Post, "/ssh/hosts/get"),
            Some(("ssh.host.get", true))
        );
        assert_eq!(
            required_scope(&Method::Post, "/ssh/hosts/get"),
            Some(RouteScope::Control)
        );
        assert_eq!(frontend_action(&Method::Get, "/ssh/hosts/get"), None);
        assert!(SERVER_CAPABILITIES.contains(&"ssh_hosts.get_v1"));
    }

    #[test]
    fn ssh_host_key_is_an_authenticated_correlated_check() {
        assert_eq!(
            frontend_action(&Method::Post, "/ssh/hosts/key"),
            Some(("ssh.host.key", true))
        );
        assert_eq!(
            required_scope(&Method::Post, "/ssh/hosts/key"),
            Some(RouteScope::Control)
        );
        assert_eq!(frontend_action(&Method::Get, "/ssh/hosts/key"), None);
    }

    #[test]
    fn ssh_host_ports_is_an_authenticated_correlated_request() {
        assert_eq!(
            frontend_action(&Method::Post, "/ssh/hosts/ports"),
            Some(("ssh.host.ports", true))
        );
        assert_eq!(
            required_scope(&Method::Post, "/ssh/hosts/ports"),
            Some(RouteScope::Control)
        );
        assert_eq!(frontend_action(&Method::Get, "/ssh/hosts/ports"), None);
        // Listing reads the Host over SSH, which can take its whole 20 s.
        assert_eq!(
            claimed_request_timeout("ssh.host.ports"),
            SSH_HOST_CLAIMED_REQUEST_TIMEOUT
        );
    }

    /// A key is trusted from the CLI only by a fingerprint the server's key
    /// matches, on the routes that check that key. No route answers a
    /// person's question about a key: that answer is the app's alone.
    /// `ssh.host.ports` takes no key: it connects with the keys already
    /// trusted for the Host, or not at all.
    #[test]
    fn no_control_route_accepts_a_key_without_a_fingerprint() {
        let key_routes = FRONTEND_ROUTES
            .iter()
            .filter(|route| route.path.starts_with("/ssh/"))
            .map(|route| route.action)
            .collect::<Vec<_>>();
        assert_eq!(
            key_routes,
            [
                "ssh.host.add",
                "ssh.host.get",
                "ssh.host.key",
                "ssh.host.pin",
                "ssh.host.ports"
            ]
        );
        for route in FRONTEND_ROUTES {
            let words = format!("{} {}", route.path, route.action);
            assert!(
                !["accept", "trust", "ask", "decide", "answer"]
                    .iter()
                    .any(|word| words.contains(word)),
                "{words}"
            );
        }
    }

    #[test]
    fn project_add_uses_authenticated_correlated_app_control() {
        assert_eq!(
            frontend_action(&Method::Post, "/project/add"),
            Some(("project.add", true))
        );
        assert_eq!(
            required_scope(&Method::Post, "/project/add"),
            Some(RouteScope::Control)
        );
        assert_eq!(frontend_action(&Method::Get, "/project/add"), None);
    }

    #[test]
    fn a_claimed_project_add_outlasts_an_ssh_connect_and_answers_before_the_cli_gives_up() {
        let budget = claimed_request_timeout("project.add");
        assert!(budget > Duration::from_secs(10));
        // cli/lib/app-control-client.mjs stops waiting after 60s.
        assert!(REQUEST_TIMEOUT + budget < Duration::from_secs(60));
    }

    #[test]
    fn ssh_host_pin_is_an_authenticated_correlated_write_of_trusted_keys() {
        assert_eq!(
            frontend_action(&Method::Post, "/ssh/hosts/pin"),
            Some(("ssh.host.pin", true))
        );
        assert_eq!(
            required_scope(&Method::Post, "/ssh/hosts/pin"),
            Some(RouteScope::Control)
        );
        assert_eq!(frontend_action(&Method::Get, "/ssh/hosts/pin"), None);
    }

    #[test]
    fn a_claimed_ssh_host_request_outlasts_a_key_check_and_answers_before_the_cli_gives_up() {
        for action in ["ssh.host.add", "ssh.host.get", "ssh.host.key", "ssh.host.pin"] {
            let budget = claimed_request_timeout(action);
            // `ssh -G`, a 10 s connect and a 20 s key exchange.
            assert!(budget > Duration::from_secs(40), "{action}");
            assert!(REQUEST_TIMEOUT + budget < Duration::from_secs(60), "{action}");
        }
    }

    #[test]
    fn unopened_visibility_is_correlated_non_destructive_app_control() {
        let route = frontend_route(&Method::Post, "/agents/unopened/visibility").unwrap();
        assert_eq!(route.action, "agents.unopened.visibility");
        assert!(route.waits_for_receipt);
        assert_eq!(route.scope, RouteScope::Control);
        assert!(!route.destructive);
        assert_eq!(
            frontend_action(&Method::Get, "/agents/unopened/visibility"),
            None
        );
        assert!(SERVER_CAPABILITIES.contains(&"unopened_agents.visibility_v1"));
    }

    #[test]
    fn manager_choice_is_correlated_non_destructive_app_control() {
        let route = frontend_route(&Method::Post, "/agents/manager-choice").unwrap();
        assert_eq!(route.action, "agents.manager-choice");
        assert!(route.waits_for_receipt);
        assert_eq!(route.scope, RouteScope::Control);
        assert!(!route.destructive);
        assert_eq!(
            frontend_action(&Method::Get, "/agents/manager-choice"),
            None
        );
        assert!(SERVER_CAPABILITIES.contains(&"agents.manager_choice_v1"));
    }

    #[test]
    fn capability_features_extend_listed_capabilities_only() {
        for (capability, features) in SERVER_CAPABILITY_FEATURES.0 {
            assert!(SERVER_CAPABILITIES.contains(capability), "{capability}");
            assert!(!features.is_empty(), "{capability}");
        }
        assert_eq!(
            serde_json::to_value(SERVER_CAPABILITY_FEATURES).unwrap(),
            serde_json::json!({
                "agent.run_background_v1": ["worker_column_floor_v1", "app_host_target_v1"],
                "ssh_hosts.get_v1": ["trusted_keys_v1", "profile_pins_v1"],
                "ssh_hosts.add_v1": ["key_check_v1", "given_fingerprint_v1", "key_v1", "key_wait_v1", "asked_by_v1", "ports_v1"],
            })
        );
    }

    #[test]
    fn frontend_routes_share_one_explicit_window_target_contract() {
        assert_eq!(frontend_window_label(&serde_json::json!({})), Ok("main"));
        assert_eq!(
            frontend_window_label(&serde_json::json!({ "windowLabel": "win-100-2" })),
            Ok("win-100-2")
        );
        assert_eq!(
            frontend_window_label(&serde_json::json!({ "windowLabel": 2 })),
            Err(())
        );
    }

    #[test]
    fn external_workspace_open_is_a_correlated_frontend_action() {
        assert_eq!(
            frontend_action(&Method::Post, "/workspace/open-external"),
            Some(("workspace.open-external", true))
        );
        assert_eq!(
            frontend_action(&Method::Get, "/workspace/open-external"),
            None
        );
    }

    #[test]
    fn space_create_and_legacy_desktop_alias_are_correlated_frontend_actions() {
        assert_eq!(
            frontend_action(&Method::Post, "/space/create"),
            Some(("space.create", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/desktop/create"),
            Some(("desktop.create", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/desktop/create"), None);
    }

    #[test]
    fn workspace_import_routes_are_correlated_and_apply_is_confirmed() {
        assert_eq!(
            frontend_action(&Method::Post, "/sessions/recent"),
            Some(("sessions.recent", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/workspace/import/preview"),
            Some(("workspace.import.preview", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/workspace/import/status"),
            Some(("workspace.import.status", true))
        );
        assert_eq!(
            frontend_action(&Method::Post, "/workspace/import/apply"),
            Some(("workspace.import.apply", true))
        );
    }

    #[test]
    fn agent_input_is_a_correlated_frontend_action() {
        // Input delivery waits for the frontend receipt because the app owns
        // the managed session's typed terminal-surface command path.
        assert_eq!(
            frontend_action(&Method::Post, "/agent/input"),
            Some(("agent.input", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/agent/input"), None);
        assert_eq!(
            frontend_action(&Method::Post, "/agent/reuse"),
            Some(("agent.reuse", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/agent/reuse"), None);
        assert_eq!(
            frontend_action(&Method::Post, "/agent/present"),
            Some(("agent.present", true))
        );
        assert_eq!(frontend_action(&Method::Get, "/agent/present"), None);
    }

    #[test]
    fn spawn_waits_for_a_preflight_receipt() {
        assert_eq!(
            frontend_action(&Method::Post, "/spawn"),
            Some(("spawn", true))
        );
    }

    #[test]
    fn duplicate_registration_does_not_replace_original_request() {
        let broker = CliRequestBroker::default();
        let original = broker.register("request-1".into()).unwrap();

        assert!(broker.register("request-1".into()).is_err());
        assert!(broker.claim("request-1").unwrap());
        broker
            .complete("request-1", serde_json::json!({ "ok": true }))
            .unwrap();
        assert_eq!(
            original.recv_timeout(Duration::from_millis(50)).unwrap()["ok"],
            true
        );
    }

    #[test]
    fn canceled_request_cannot_be_claimed_or_completed() {
        let broker = CliRequestBroker::default();
        let _receiver = broker.register("request-1".into()).unwrap();

        assert!(matches!(
            broker.after_timeout("request-1").unwrap(),
            request_broker::RequestWait::Unclaimed
        ));
        assert!(!broker.claim("request-1").unwrap());
        assert!(broker.complete("request-1", Value::Null).is_err());
    }

    #[test]
    fn claimed_request_cannot_be_canceled_as_pending() {
        let broker = CliRequestBroker::default();
        let receiver = broker.register("request-1".into()).unwrap();

        assert!(broker.claim("request-1").unwrap());
        assert!(matches!(
            broker.after_timeout("request-1").unwrap(),
            request_broker::RequestWait::Claimed(_)
        ));
        broker
            .complete("request-1", serde_json::json!({ "ok": true }))
            .unwrap();
        assert_eq!(receiver.recv().unwrap()["ok"], true);
    }

    #[test]
    fn unclaimed_completion_preserves_request_for_a_later_claim() {
        let broker = CliRequestBroker::default();
        let receiver = broker.register("request-1".into()).unwrap();

        assert!(broker.complete("request-1", Value::Null).is_err());
        assert!(broker.claim("request-1").unwrap());
        broker
            .complete("request-1", serde_json::json!({ "ok": true }))
            .unwrap();
        assert_eq!(receiver.recv().unwrap()["ok"], true);
    }

    #[test]
    fn route_table_classifications_hold() {
        // (method, path)와 action은 유일해야 한다 — 중복은 조용한 섀도잉이다.
        let mut seen_paths = std::collections::HashSet::new();
        let mut seen_actions = std::collections::HashSet::new();
        for route in FRONTEND_ROUTES {
            assert!(
                seen_paths.insert((format!("{:?}", route.method), route.path)),
                "duplicate route path: {}",
                route.path
            );
            assert!(
                seen_actions.insert(route.action),
                "duplicate route action: {}",
                route.action
            );
            // Report 라우트는 fire-and-forget이어야 한다 — receipt 대기 경로가
            // report 토큰으로 열리면 스코프 경계가 무의미해진다.
            if route.scope == RouteScope::Report {
                assert!(
                    !route.waits_for_receipt,
                    "report-scope route must be fire-and-forget: {}",
                    route.path
                );
                assert!(
                    !route.destructive,
                    "report-scope route cannot be destructive: {}",
                    route.path
                );
            }
        }
        // 파괴적 라우트 목록은 의도적으로 명시한다 — 여기 추가하려면 confirm
        // 게이트와 CLI 프롬프트를 함께 갖춰야 한다.
        let destructive: Vec<&str> = FRONTEND_ROUTES
            .iter()
            .filter(|route| route.destructive)
            .map(|route| route.path)
            .collect();
        assert_eq!(
            destructive,
            [
                "/workspace/import/apply",
                "/pane/close",
                "/hmux/stop",
                "/hmux/cleanup-exited"
            ]
        );
    }

    #[test]
    fn dure_notify_reaches_a_torn_out_window_while_main_is_closed() {
        let torn_out = || Some("win-100-0".to_owned());
        let main_closed = |label: &str| label != "main";
        let none = serde_json::json!({});
        // Main closed: `dure notify` goes through the torn-out window.
        assert_eq!(
            delivering_window_label("agent.notify", &none, "main", main_closed, torn_out),
            "win-100-0"
        );
        // Main open, or no full window at all: main, as before.
        assert_eq!(
            delivering_window_label("agent.notify", &none, "main", |_| true, torn_out),
            "main"
        );
        assert_eq!(
            delivering_window_label("agent.notify", &none, "main", main_closed, || None),
            "main"
        );
        // A request that names its window keeps it.
        let named = serde_json::json!({ "windowLabel": "win-200-0" });
        assert_eq!(
            delivering_window_label("agent.notify", &named, "win-200-0", |_| false, torn_out),
            "win-200-0"
        );
        // Every other route keeps main, and fails fast while it is closed.
        assert_eq!(
            delivering_window_label("pane.open", &none, "main", main_closed, torn_out),
            "main"
        );
    }

    #[test]
    fn scope_is_resolved_for_every_known_route() {
        assert_eq!(
            required_scope(&Method::Post, "/agent/launch-preference"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/agent/notify"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            frontend_action(&Method::Post, "/agent/notify"),
            Some(("agent.notify", true))
        );
        assert!(claimed_by_alerting_window("agent.notify"));
        assert!(!claimed_by_alerting_window("pane.open"));
        assert_eq!(
            required_scope(&Method::Post, "/hooks/claude"),
            Some(RouteScope::Report)
        );
        assert_eq!(
            required_scope(&Method::Get, "/ping"),
            Some(RouteScope::Report)
        );
        assert_eq!(
            required_scope(&Method::Post, "/transcript"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/spawn"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/spawn/v2"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Get, "/spawn/abc123/journal"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/qa/hmux/runtime/prepare"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Get, "/qa/hmux/window-focus/controller-ready"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/qa/hmux/window-focus/start"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/hmux/stop"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/hmux/remote-shell"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/perf/report"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/diagnostics"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/sessions/recent"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Post, "/workspace/import/apply"),
            Some(RouteScope::Control)
        );
        assert_eq!(required_scope(&Method::Post, "/unknown"), None);
        assert_eq!(
            required_scope(&Method::Post, "/worktree/presentation/export"),
            Some(RouteScope::Control)
        );
        assert_eq!(
            required_scope(&Method::Get, "/worktree/presentation/export"),
            None
        );
        // GET으로 frontend 라우트를 치면 미지 라우트다(404 경로).
        assert_eq!(required_scope(&Method::Get, "/hmux/stop"), None);
        // 웹뷰 리로드는 Control 스코프의 직접 처리 라우트다 — report 토큰으로
        // 사용자 화면을 리로드시킬 수 없어야 한다.
        assert_eq!(
            required_scope(&Method::Post, "/webview/reload"),
            Some(RouteScope::Control)
        );
        assert_eq!(required_scope(&Method::Get, "/webview/reload"), None);
    }

    /// Reporting routes are answered on the accept loop, so none may wait on
    /// the WebView: a receipt wait there would again hold every hook report
    /// and liveness check behind it.
    #[test]
    fn no_reporting_route_waits_for_a_frontend_receipt() {
        for route in FRONTEND_ROUTES {
            if route.scope == RouteScope::Report {
                assert!(
                    !route.waits_for_receipt,
                    "{} is a reporting route and must answer without a receipt",
                    route.path
                );
            }
        }
    }

    /// orca식 allowlist 소스 스캔 — server.rs(테스트 모듈 제외)의 경로형
    /// 문자열 리터럴 전수를 선언된 분류 집합과 비교한다. 새 라우트를
    /// 테이블/required_scope에 분류 없이 추가하면 이 테스트가 실패한다.
    #[test]
    fn every_route_literal_is_classified() {
        // 테스트 모듈은 스캔에서 제외 — 픽스처 경로가 allowlist를 오염시키지
        // 않게 한다. 마커가 사라지면 스캔 범위가 조용히 넓어지므로 존재를
        // 단언한다.
        let source = include_str!("server.rs");
        let (source, _) = source
            .split_once("#[cfg(test)]\nmod tests {")
            .expect("server.rs must contain the test module marker");
        let path_like = |segment: &str| {
            segment.len() > 1
                && segment.starts_with('/')
                && segment.chars().all(|character| {
                    character.is_ascii_lowercase()
                        || character.is_ascii_digit()
                        || "/_-.".contains(character)
                })
        };
        let mut found: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for segment in source.split('"') {
            if path_like(segment) {
                found.insert(segment);
            }
        }
        let declared: std::collections::BTreeSet<&str> = FRONTEND_ROUTES
            .iter()
            .map(|route| route.path)
            .chain([
                // 서버 루프가 직접 처리하는 라우트(required_scope에 분류됨).
                "/ping",
                "/transcript",
                "/hooks/claude",
                "/webview/reload",
                "/ssh/hosts/key/ask",
                "/spawn/v2",
                "/spawn/",
                "/qa/",
                // /spawn/<id>/journal 접미사 매칭 조각.
                "/journal",
                // QA 라우트(debug 전용, Control 분류).
                "/qa/hmux/runtime/prepare",
                "/qa/hmux/window-focus/controller-ready",
                "/qa/hmux/window-focus/start",
                "/qa/hmux/window-focus/abort",
                "/qa/hmux/window-focus/status",
                "/qa/hmux/window-focus/snapshot",
                "/qa/hmux/window-focus/step",
                "/qa/hmux/window-focus/scroll-rows",
                "/qa/hmux/window-focus/focus",
                "/qa/hmux/window-focus/release-control",
                "/qa/hmux/window-focus/inject",
                "/qa/hmux/window-focus/close",
                "/qa/hmux/window-focus/open-large-view",
                "/qa/hmux/window-focus/presentation",
                "/qa/hmux/window-focus/resize",
                "/qa/hmux/window-focus/resize-render/activate",
                "/qa/hmux/window-focus/restart",
                "/qa/hmux/window-focus/finish",
            ])
            .collect();
        assert_eq!(
            found, declared,
            "route-like string literals in server.rs must match the declared allowlist — classify new routes in FRONTEND_ROUTES or required_scope, then add them here"
        );
    }

    /// `dure client host key --wait` reads a Host's ask from disk, on the
    /// control thread, with no window and no dial; it answers nothing.
    #[test]
    fn the_host_key_ask_route_reads_the_ask_and_never_answers_it() {
        use crate::ssh::accepted::DureKeys;
        assert_eq!(
            required_scope(&Method::Post, "/ssh/hosts/key/ask"),
            Some(RouteScope::Control)
        );
        assert_eq!(frontend_action(&Method::Post, "/ssh/hosts/key/ask"), None);
        let read = |keys: Option<DureKeys>, body: Value| {
            let response = host_key_answer_in(keys, &body);
            let status = response.status_code().0;
            let body: Value = serde_json::from_slice(&response.into_reader().into_inner()).unwrap();
            (status, body)
        };
        let dir = tempfile::tempdir().unwrap();
        let at = || Some(DureKeys::at(dir.path().join("ssh")));
        for body in [
            serde_json::json!({}),
            serde_json::json!({ "hostId": "" }),
            serde_json::json!({ "hostId": "host 1" }),
            serde_json::json!({ "hostId": 7 }),
            serde_json::json!({ "hostId": "host-1", "name": "db,other" }),
            serde_json::json!({ "hostId": "host-1", "name": null }),
        ] {
            assert_eq!(read(at(), body.clone()).0, 400, "{body}");
        }
        let (status, answer) = read(at(), serde_json::json!({ "hostId": "host-1" }));
        assert_eq!(status, 200);
        assert_eq!(
            answer,
            serde_json::json!({ "ok": true, "hostId": "host-1", "ask": null, "accepted": [] })
        );
        assert_eq!(read(None, serde_json::json!({ "hostId": "host-1" })).1, answer);
        std::fs::create_dir_all(dir.path().join("ssh")).unwrap();
        std::fs::write(dir.path().join("ssh/key-asks.json"), b"{not json").unwrap();
        let (status, refused) = read(at(), serde_json::json!({ "hostId": "host-1" }));
        assert_eq!(status, 409);
        assert_eq!(refused["error"]["code"], "ssh_host_key_asks_unreadable");
        // The file stays as it was: the route reads, it writes nothing.
        assert_eq!(
            std::fs::read(dir.path().join("ssh/key-asks.json")).unwrap(),
            b"{not json"
        );
    }

    /// A slow Host never spends the hook's budget: the report is answered
    /// while the Host still holds it, and it reaches the Host afterwards.
    #[test]
    fn a_claude_hook_report_is_answered_once_queued_and_reaches_the_broker_later() {
        use std::sync::Mutex;

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let (release, released) = mpsc::channel::<()>();
        let (applied, reached_host) = mpsc::channel();
        let (released, applied) = (Mutex::new(released), Mutex::new(applied));
        let reports = ordered_reports::OrderedReports::new(
            managed_claude::ForwardedClaudeHook::host_session,
            move |hook: managed_claude::ForwardedClaudeHook| {
                released.lock().unwrap().recv().unwrap();
                applied.lock().unwrap().send((hook.source_sequence, hook.event)).unwrap();
            },
        );
        let serving = std::thread::spawn(move || {
            serve_claude_hook(server.recv().unwrap(), &reports);
            reports
        });

        let body = r#"{"hook_event_name":"Stop","session_id":"fixture-conversation","prompt_id":"fixture-prompt-0001","background_tasks":[],"session_crons":[]}"#;
        let fence = [
            ("Session-Id", "fixture-session"),
            ("Workspace-Id", "fixture-workspace"),
            ("Runner-Principal", "fixture-principal"),
            ("Runner-Instance", "fixture-runner"),
            ("Channel-Epoch", "1"),
            ("Host-Instance-Id", "fixture-host"),
            ("Terminal-Epoch", "fixture-terminal"),
            ("Source-Sequence", "42"),
        ]
        .iter()
        .map(|(name, value)| format!("X-Hebbian-Hmux-{name}: {value}\r\n"))
        .collect::<String>();
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            stream,
            "POST /hooks/claude HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{fence}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 202"), "{answer}");
        let (_, answered) = answer.split_once("\r\n\r\n").unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(answered).unwrap(),
            serde_json::json!({ "ok": true, "accepted": true })
        );
        let _reports = serving.join().unwrap();
        assert!(reached_host.try_recv().is_err(), "the broker still holds it");

        release.send(()).unwrap();
        assert_eq!(
            reached_host.recv_timeout(Duration::from_secs(5)).unwrap(),
            (42, serde_json::from_str::<Value>(body).unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn server_descriptor_is_published_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let directory =
            std::env::temp_dir().join(format!("hebbian-ide-server-test-{}", gen_token().unwrap()));
        std::fs::create_dir(&directory).unwrap();

        let descriptor = ServerDescriptor {
            app_instance_lock_version: crate::app_instance::LOCK_VERSION,
            schema_version: 1,
            api_version: CLI_API_VERSION,
            package_version: "0.1.4",
            build_id: "0.1.4+fixture",
            port: 6767,
            token: "test-token".into(),
            report_token: "report-token".into(),
            channel: "dev-test-a1b2c3d4".into(),
            generation: "generation-1".into(),
            process_id: 42,
            started_at_unix_ms: 1_722_121_600_000,
            capabilities: SERVER_CAPABILITIES,
            capability_features: SERVER_CAPABILITY_FEATURES,
            local_api: None,
        };
        write_server_descriptor(&directory, &descriptor).unwrap();

        let path = directory.join("server.json");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let contents: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(contents["schemaVersion"], 1);
        assert_eq!(contents["apiVersion"], CLI_API_VERSION);
        assert_eq!(contents["packageVersion"], "0.1.4");
        assert_eq!(contents["buildId"], "0.1.4+fixture");
        assert_eq!(contents["port"], 6767);
        assert_eq!(contents["token"], "test-token");
        assert_eq!(contents["reportToken"], "report-token");
        assert_eq!(contents["channel"], "dev-test-a1b2c3d4");
        assert_eq!(contents["generation"], "generation-1");
        assert_eq!(contents["processId"], 42);
        assert_eq!(contents["startedAtUnixMs"], 1_722_121_600_000u64);
        assert_eq!(
            contents["capabilities"],
            serde_json::json!([
                "managed_claude_host_report_v1",
                "managed_claude_host_report_causality_v1",
                "performance_report.terminal_input_v1",
                "provider_transcript.read_v1",
                "quick_commands_v1",
                "pane_actions.arguments_results_v1",
                "terminal_pane.create_v1",
                "space.create_background_v1",
                "pane.move_v1",
                "mobile_pane.open_v1",
                "file_pane.open_v1",
                "file_window.present_v1",
                "project_registration.add_v1",
                "ssh_hosts.add_v1",
                "ssh_hosts.get_v1",
                "worktree.presentation_export_v1",
                "browser.presentation_v1",
                "unopened_agents.visibility_v1",
                "agent.launch_preference_v1",
                "agent.launch_account_v1",
                "agent.run_background_v1",
                "hmux.input.draft_guard_v1",
                "hmux.attach.agent_runtime_v1",
                "agent.run_parent_v1",
                "agent.run_start_order_v1",
                "agent.notify_v1",
                "agent.run_parent_agent_v1",
                "pane.close_expected_binding_v1",
                "agents.manager_choice_v1"
            ])
        );
        assert_eq!(
            contents["capabilityFeatures"],
            serde_json::json!({
                "agent.run_background_v1": ["worker_column_floor_v1", "app_host_target_v1"],
                "ssh_hosts.get_v1": ["trusted_keys_v1", "profile_pins_v1"],
                "ssh_hosts.add_v1": ["key_check_v1", "given_fingerprint_v1", "key_v1", "key_wait_v1", "asked_by_v1", "ports_v1"],
            })
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
