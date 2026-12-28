//! The menu an agent's program opens by itself when its turn stops at a usage
//! limit (agy). It takes the keys, and Enter takes the row it selects, which
//! buys credits. The Host keeps every prompt out while a menu is open, so the
//! prompt that goes on after the limit closes this one first.
use std::thread;
use std::time::{Duration, Instant};

use dure_app::WorkflowPromptDeliveryFailureV1;
use dure_provider_hooks::program_status::limit_menu_open;
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, ClientError, LocalSessionCatalog, SessionFence,
    SessionSelector, TerminalSurfaceAccess, TerminalSurfaceAttachment,
};

use super::{PROMPT_DELIVERY_TIMEOUT, connect_agent_prompt, prompt_failure};

const CLOSES_WITHIN: Duration = Duration::from_secs(5);

/// Whether the agent rests at a failed turn with such a menu open. While it
/// works, Escape would interrupt it.
pub(super) fn shown_on(surface: &TerminalSurfaceAttachment) -> bool {
    surface.initial_agent_runtime_state().is_some_and(|state| {
        state.activity == AgentRuntimeActivity::Waiting
            && state.attention == AgentRuntimeAttention::Error
    }) && surface
        .initial_provider_conversation_identity()
        .is_some_and(|identity| {
            limit_menu_open(&identity.provider_id, surface.current_frame().text())
        })
}

/// Presses Escape once and returns the agent's terminal once the menu is
/// gone. A menu that stays gets no prompt.
pub(super) fn close(
    catalog: &LocalSessionCatalog,
    fence: &SessionFence,
) -> Result<TerminalSurfaceAttachment, WorkflowPromptDeliveryFailureV1> {
    press_escape(catalog, fence).map_err(|error| prompt_failure(error.code(), false))?;
    let deadline = Instant::now() + CLOSES_WITHIN;
    loop {
        let surface = connect_agent_prompt(catalog, fence)?;
        if !shown_on(&surface) {
            return Ok(surface);
        }
        let _ = surface.detach();
        if Instant::now() >= deadline {
            return Err(prompt_failure("workflow_prompt_state_stale", false));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn press_escape(catalog: &LocalSessionCatalog, fence: &SessionFence) -> Result<(), ClientError> {
    let session = catalog.open(&SessionSelector::new(
        &fence.session_id,
        Some(fence.workspace_id.clone()),
    ))?;
    // Another generation shows a screen of its own.
    if !session.descriptor().matches_fence(fence) {
        return Ok(());
    }
    let mut writer = session
        .connect_with_options(TerminalSurfaceAttachment::connection_options(
            TerminalSurfaceAccess::Writer,
            None,
        ))
        .and_then(TerminalSurfaceAttachment::from_connection)?;
    // The person may have closed it meanwhile.
    let pressed = if shown_on(&writer) {
        let escape = || "Escape".to_owned();
        writer
            .send_key_confirmed(escape(), escape(), 0, false, PROMPT_DELIVERY_TIMEOUT)
            .map(drop)
    } else {
        Ok(())
    };
    let _ = writer.detach();
    pressed
}

#[cfg(all(test, unix))]
mod tests;
