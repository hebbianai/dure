//! The menu an agent's program opens by itself when its turn stops at a usage
//! limit (agy). It takes the keys, and Enter takes the row it selects, which
//! buys credits. The Host keeps every prompt out while a menu is open, so a
//! prompt that goes on in the conversation closes this one first. A Host that
//! predates that types into a menu, so none goes to one from here either.
use std::thread;
use std::time::{Duration, Instant};

use dure_app::WorkflowPromptDeliveryFailureV1;
use dure_provider_hooks::program_status::{OpenMenu, open_menu};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, ClientError, LocalSessionCatalog, SessionFence,
    SessionSelector, TerminalSurfaceAccess, TerminalSurfaceAttachment,
};

use super::{PROMPT_DELIVERY_TIMEOUT, connect_agent_prompt, prompt_failure};

const CLOSES_WITHIN: Duration = Duration::from_secs(5);

/// The agent's terminal with no menu open. Escape closes one that opened at a
/// limit; any other is the person's, and the prompt is not written.
pub(super) fn past(
    mut surface: TerminalSurfaceAttachment,
    catalog: &LocalSessionCatalog,
    fence: &SessionFence,
    conversation: &str,
) -> Result<TerminalSurfaceAttachment, WorkflowPromptDeliveryFailureV1> {
    let mut deadline = None;
    while let Some(menu) = menu_on(&surface, conversation) {
        let _ = surface.detach();
        match deadline {
            None if menu == OpenMenu::AtLimit => {
                press_escape(catalog, fence, conversation)
                    .map_err(|error| prompt_failure(error.code(), false))?;
                deadline = Some(Instant::now() + CLOSES_WITHIN);
            }
            Some(deadline) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(100));
            }
            _ => return Err(prompt_failure("workflow_prompt_state_stale", false)),
        }
        surface = connect_agent_prompt(catalog, fence)?;
    }
    Ok(surface)
}

/// The menu open there. One at a limit counts as such only where
/// `conversation` rests at a failed turn: while the agent works, Escape would
/// interrupt it.
fn menu_on(surface: &TerminalSurfaceAttachment, conversation: &str) -> Option<OpenMenu> {
    let identity = surface.initial_provider_conversation_identity()?;
    let menu = open_menu(&identity.provider_id, surface.current_frame().text())?;
    let failed = surface.initial_agent_runtime_state().is_some_and(|state| {
        state.activity == AgentRuntimeActivity::Waiting
            && state.attention == AgentRuntimeAttention::Error
    });
    Some(if failed && identity.conversation_id == conversation {
        menu
    } else {
        OpenMenu::Other
    })
}

fn press_escape(
    catalog: &LocalSessionCatalog,
    fence: &SessionFence,
    conversation: &str,
) -> Result<(), ClientError> {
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
    let pressed = if menu_on(&writer, conversation) == Some(OpenMenu::AtLimit) {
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
