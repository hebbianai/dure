use dure_hub_protocol::session_resume::{ResumeOutcome, ResumeSession};
use dure_phone_hub::host::THIS_BOX_ID;

const AGENT: &str = "coordinator-1";

pub(super) fn target() -> ResumeSession {
    ResumeSession {
        agent_id: AGENT.into(),
        session_id: "coordinator-session".into(),
        workspace_id: "coordinator-workspace".into(),
        terminal_epoch: "coordinator-terminal".into(),
        box_id: THIS_BOX_ID.into(),
        action_id: "press".into(),
    }
}
