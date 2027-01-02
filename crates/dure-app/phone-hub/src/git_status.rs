//! 폰이 물어본 변경 파일을, 그것을 아는 유일한 곳까지 나르고 결과를 기다린다.
//!
//! # 왜 여기서 읽지 않나
//!
//! Rust 쪽에 `git status` 를 부를 수단은 있다. 그런데 폰이 보내는 것은 **hmux
//! 세션 id** 이고, 그 id 를 워크트리 경로로 옮기는 표는 화면이 들고 있다 —
//! 에이전트·프로젝트·space 는 전부 앱의 개념이다. 같은 대응을 Rust 에 한 벌 더
//! 만들면 두 벌이 갈리는 날 폰은 **다른 저장소의 변경 목록**을 보게 되고, 그
//! 화면은 정상으로 보인다.
//!
//! 그래서 이 모듈은 화면까지 배달하고 결과를 기다린다. 어느
//! 저장소인지 아는 것은 화면의 몫이다.

use super::roundtrip::{Deliver, deliver_or};
use crate::permission::PhonePermission;
use dure_hub_protocol::HubGitStatusResult;
use serde::Serialize;

/// 폰이 물어본 내용 그대로.
#[derive(Clone, Debug, Serialize)]
pub struct GitStatusRequest {
    pub session_id: String,
    pub want: dure_hub_protocol::hello::GitStatusWant,
    /// 읽기인가, 아니면 무엇을 바꿔 달라는 것인가.
    #[serde(flatten)]
    pub intent: GitStatusIntent,
}

/// A write returns the refreshed change list through the same round trip as a read.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum GitStatusIntent {
    /// 그냥 읽는다.
    Read,
    /// 저장소를 바꾼다. 무엇을 바꾸는지는 닫힌 갈래가 말한다.
    Write {
        /// 이 누름의 이름. 끊긴 답 뒤의 재시도가 커밋을 둘 만들지 않게 한다.
        action_id: String,
        action: dure_hub_protocol::hello::SourceControlAction,
    },
}

impl GitStatusIntent {
    /// What the phone hears when this desktop has no screen to ask (a test's
    /// hub). Closing silently would read as no answer at all.
    fn unavailable(&self) -> &'static str {
        match self {
            Self::Read => "This desktop cannot read the change list",
            Self::Write { .. } => "This desktop cannot modify the repository",
        }
    }
}

/// 변경 목록을 읽어 줄 수 있는 쪽에게 넘기고, 결과를 기다리는 길.
///
/// 트레이트인 이유는 허브를 Tauri 없이
/// 시험할 수 있어야 하고, 이 왕복의 실패 경로(응답 없음)를 시험이 직접 만들 수
/// 있어야 한다.
pub type GitStatusSink = dyn Deliver<GitStatusRequest, HubGitStatusResult>;

/// Hand the request to the screen, which alone knows the session's worktree,
/// whether it reads or writes.
pub fn answer(
    sink: Option<&GitStatusSink>,
    request: GitStatusRequest,
    permission: &PhonePermission,
) -> HubGitStatusResult {
    deliver_or(sink, request, permission, |request| {
        HubGitStatusResult::refused(request.intent.unavailable())
    })
}

/// 아직 화면의 답을 기다리는 왕복들. 규칙은 [`super::roundtrip`] 한 벌이다.
pub type PendingGitStatus = super::roundtrip::PendingRoundTrips<HubGitStatusResult>;

impl super::roundtrip::RoundTrip for HubGitStatusResult {
    const PREFIX: &'static str = "git-status";
    const EVENT: &'static str = "hub://git-status";

    fn undeliverable() -> Self {
        Self::refused("Could not forward the request to the desktop client")
    }

    fn timed_out() -> Self {
        Self::refused("The desktop client did not return the change list")
    }
}

/// The answer as it crosses the screen link, in the codec the phone reads.
impl super::screen_link::ScreenKind for HubGitStatusResult {
    fn encode_answer(&self) -> Result<Vec<u8>, dure_hub_protocol::frame::FrameError> {
        dure_hub_protocol::git_status::encode(self)
    }

    fn read_answer(reader: &mut impl std::io::Read) -> Option<Self> {
        dure_hub_protocol::git_status::read(reader).ok()
    }
}
