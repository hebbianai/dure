//! The menu an agent's program opens by itself when its turn stops at a usage
//! limit (agy). It takes the keys, and Enter takes the row it selects, which
//! buys credits. The Host keeps every prompt out while a menu is open, so a
//! prompt that goes on in the conversation closes this one first. A Host that
//! predates that types into a menu, so none goes to one from here either.
use std::thread;
use std::time::{Duration, Instant};

use dure_app::WorkflowPromptDeliveryFailureV1;
use dure_provider_hooks::program_status::{OpenMenu, host_dismisses_limit_menu, open_menu};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, ClientError, LIMIT_MENU_DISMISS_CAPABILITY,
    LocalSessionCatalog, SessionFence, SessionSelector, TerminalSurfaceAccess,
    TerminalSurfaceAttachment,
};

use super::{PROMPT_DELIVERY_TIMEOUT, connect_agent_prompt, prompt_failure};

const CLOSES_WITHIN: Duration = Duration::from_secs(5);

/// Whether the exact session generation advertises `limit_menu_dismiss_v1`,
/// so the Host itself owns closing the `"Quota limit reached"` menu with its
/// guarded Escape (after verifying the reset and 60-second person quiet window).
fn host_owns_quota_limit_menu(catalog: &LocalSessionCatalog, fence: &SessionFence) -> bool {
    catalog
        .open(&SessionSelector::new(
            &fence.session_id,
            Some(fence.workspace_id.clone()),
        ))
        .ok()
        .filter(|session| session.descriptor().matches_fence(fence))
        .is_some_and(|session| {
            session
                .descriptor()
                .lists_capability(LIMIT_MENU_DISMISS_CAPABILITY)
        })
}

/// Whether `surface` shows the `"Quota limit reached"` menu that a Host
/// advertising `limit_menu_dismiss_v1` closes on its own.
fn is_host_guarded_quota_menu(surface: &TerminalSurfaceAttachment) -> bool {
    surface
        .initial_provider_conversation_identity()
        .is_some_and(|identity| {
            host_dismisses_limit_menu(&identity.provider_id, surface.current_frame().text())
        })
}

/// The agent's terminal with no menu open. Where the Host lists
/// `limit_menu_dismiss_v1` and the menu is `"Quota limit reached"`, only the
/// Host's guarded Escape may close it, so the prompt is refused as not written.
/// For older Hosts and for the other limit-menu titles, Escape closes it here;
/// any other menu is the person's, and the prompt is not written.
pub(super) fn past(
    mut surface: TerminalSurfaceAttachment,
    catalog: &LocalSessionCatalog,
    fence: &SessionFence,
    conversation: &str,
) -> Result<TerminalSurfaceAttachment, WorkflowPromptDeliveryFailureV1> {
    let mut deadline = None;
    while let Some(menu) = menu_on(&surface, conversation) {
        let leave_to_host = menu == OpenMenu::AtLimit
            && is_host_guarded_quota_menu(&surface)
            && host_owns_quota_limit_menu(catalog, fence);
        let _ = surface.detach();
        if leave_to_host {
            return Err(prompt_failure("workflow_prompt_state_stale", false));
        }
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
    let host_guarded = session
        .descriptor()
        .lists_capability(LIMIT_MENU_DISMISS_CAPABILITY);
    let mut writer = session
        .connect_with_options(TerminalSurfaceAttachment::connection_options(
            TerminalSurfaceAccess::Writer,
            None,
        ))
        .and_then(TerminalSurfaceAttachment::from_connection)?;
    // The person may have closed it meanwhile, or it may be the Host-guarded
    // "Quota limit reached" menu on a Host listing `limit_menu_dismiss_v1`.
    let pressed = if menu_on(&writer, conversation) == Some(OpenMenu::AtLimit)
        && !(host_guarded && is_host_guarded_quota_menu(&writer))
    {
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

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(all(test, unix))]
mod tests;
