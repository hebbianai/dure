//! A dialog the running program reports or draws that nothing else reports.
//!
//! A launched CLI can take its first brief on the command line. Its live
//! controls can stand in for absent reports and status. These raise the
//! same terminal wait and reserve the keys. They never authorize an answer.
//!
//! A program that speaks the Program Status Protocol reports `blocked` while
//! a dialog of its own waits on the person, including dialogs its provider
//! adapter never reports: an offer after a turn, a notice the program shows
//! behind a gateway. Once the program has said so for a short grace, and
//! while no provider report raised an attention of its own, the Host
//! publishes that wait as `input_required` with the reason
//! `terminal_dialog` (see `person_wait`), so every view reads one fact. It
//! ends when the program stops reporting `blocked`, and a provider attention
//! always replaces it. A review left open at the program's own prompt is one
//! too, until the provider says that its turn asks for nothing
//! (`program_status::open_review`).
//!
//! The grace starts again whenever the dialog may be another one: when the
//! program reports a dialog of another kind, when the person submits,
//! presses Escape or types a key that may answer it, and when a provider
//! attention it stood behind clears (the provider's `working` after an
//! approval can arrive before the program's own).
//!
//! A provider's own confirmation after it signed in is such a dialog too
//! (Claude Code's "Login successful. Press Enter to continue"): the provider
//! reported the sign-in and its program status shows nothing, so the Host
//! raises it at once, with no grace, also over a turn that failed before the
//! person ran the sign-in, and follows it as a `SignInConfirmation` until the
//! person's answer settles.
//!
//! A program may also open a menu below its prompt and report nothing of it,
//! as agy does at a usage limit. The Host raises no wait for that, but reads
//! the menu from the screen and writes nothing into it for a sender
//! (`dialog_holds_keys`).
//!
//! A provider may also draw a full-screen startup dialog without reporting
//! OSC 7501 `blocked`, as Codex does for its model migration menu when a
//! superseded model comes from the user's own config. The Host reads that
//! dialog from the screen (`StartupDialogState`), raises `input_required`
//! (`terminal_dialog`) immediately so every view shows the person's wait,
//! holds senders' writes until it closes (`terminal_dialog_open`), and lets
//! keys that choose or answer it clear without sticking as a draft.
use super::TerminalReplay;
use super::agent_runtime::{InputAcknowledgement, ProgramStatusRead};
use super::approval_dialog::text_of;
use super::cli_editors::CliEditor;
use super::line_reading::{LINE_SETTLE, drawn_rule};
use crate::local_protocol::{
    AgentProvider, AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeStateProjection,
    DismissLimitMenuRefusal, ProgramStatusBlockedKind, ProgramStatusState,
};
use std::time::{Duration, Instant};

/// How long a program's `blocked` stands before the Host raises it. A
/// provider reports some of its prompts a moment after the program draws
/// them; a report within the grace raises its own attention instead, so
/// such an approval does not first read as a plain input wait. A provider
/// slower than the grace still replaces the wait once it reports.
pub(super) const TERMINAL_DIALOG_GRACE: Duration = Duration::from_secs(3);

/// How long after a person typed into the running program's usage-limit menu
/// the Host refuses to press Escape to close it, leaving the menu to them.
pub const LIMIT_MENU_PERSON_QUIET: Duration = Duration::from_secs(60);

/// How long after writing a dismiss Escape the Host refuses another, giving
/// the program time to redraw and close the menu without a double Escape.
const LIMIT_MENU_DISMISS_COOLDOWN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
pub(super) struct DrawnDialog {
    kind: ProgramStatusBlockedKind,
    since: Instant,
    repaint: Option<Instant>,
}

/// The confirmation a provider shows once it signed in (Claude Code's
/// "Login successful. Press Enter to continue"), which its program status
/// does not report as a dialog. Any newer report of a sign-in opens it,
/// whether it ends the gate the provider was stopped at or a person ran the
/// sign-in themselves (Claude Code's `/login`). Like `ProviderPrompt`,
/// only its episode's idle reports keep it; any other report, a completed
/// turn included, means the provider moved past it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SignInConfirmation {
    #[default]
    Closed,
    /// It shows and waits for the person.
    Open,
    /// The person's Enter or Escape reached it at this time. Either key
    /// closes it, but the provider may still draw it while it finishes the
    /// sign-in, and may start a turn from it: Claude Code retries a turn
    /// that failed on the sign-in. It holds the keys until its grace passes
    /// with the program not working, and then the Enter that answered it
    /// was taken up. Work the program reports first ends it, and that
    /// turn's reports settle the Enter instead.
    Answered(Instant),
}

/// A full-screen startup dialog drawn on the terminal without OSC 7501
/// `blocked` (such as Codex's model migration prompt).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum StartupDialogState {
    #[default]
    Closed,
    /// Shown on screen. Always due (`input_required` / `terminal_dialog`)
    /// until the screen redraws past it, so senders wait and the session
    /// never reads quiescent while it is visible. `answered` records when a
    /// key that may answer or dismiss it reached the PTY so typing right
    /// after an answer is preserved as a draft; if the screen is still drawn
    /// after `TERMINAL_DIALOG_GRACE`, `answered` clears so another answer key
    /// does not stick as a draft.
    Open { answered: Option<Instant> },
}

/// Whether the dialog whose grace started at `grace_started` is due at `now`.
fn grace_over(grace_started: Option<Instant>, now: Instant) -> bool {
    grace_started.is_some_and(|since| now.saturating_duration_since(since) >= TERMINAL_DIALOG_GRACE)
}

impl TerminalReplay {
    /// The numbered option selected in the live resume menu (#5384). The
    /// explanation wraps with the pane. Only the options and footer at the
    /// bottom distinguish the menu from the conversation above it.
    pub(super) fn resume_choice(&self) -> Option<u8> {
        if self.current_agent_provider().or(self.launch_provider) != Some(AgentProvider::Claude)
            || self.output_stopped
            || self.recovered_history_boundary.is_some()
            || self.synchronized_update.is_open()
        {
            return None;
        }
        let screen = self.screen_contents();
        let mut lines = screen
            .lines()
            .rev()
            .map(str::trim)
            .filter(|line| !line.is_empty());
        if lines.next()? != "enter to confirm · esc to cancel" {
            return None;
        }
        let mut selected = None;
        for (number, label) in [
            (3, "3. Don't ask again"),
            (2, "2. Resume full session as-is"),
            (1, "1. Resume from summary"),
        ] {
            let mut line = lines.next()?;
            if let Some(option) = line.strip_prefix("❯ ") {
                if selected.replace(number).is_some() {
                    return None;
                }
                line = option;
            }
            let suffix = line.strip_prefix(label)?;
            if !(suffix.is_empty()
                || number == 1 && suffix.starts_with(" (") && suffix.ends_with(')'))
            {
                return None;
            }
        }
        selected
    }

    /// Whether text and Enter written now would answer something other than
    /// the prompt: a dialog (`terminal_dialog_open`) or a menu the program
    /// drew (`menu_open`). Writes the Host admits for a sender do not go out:
    /// a prompt to a running conversation refuses, and a fresh agent's brief
    /// and a draft-guarded write wait. Ordinary input still reaches it, and
    /// what the person's keys do to their line is read as without the menu.
    pub(super) fn dialog_holds_keys(&self) -> bool {
        self.terminal_dialog_open() || self.menu_open() || self.editor_choice()
    }

    /// The rows below the prompt's bottom rule (or all visible rows when a
    /// short pane scrolled the prompt rule out of view) when the running
    /// program shows a menu (`menu_row`), ordered top-to-bottom, along with
    /// whether a full-width prompt rule separated the menu from rows above it.
    fn menu_region_lines(&self) -> Option<(Vec<String>, bool)> {
        let running = self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running);
        let menu_row = self.menu_row().filter(|_| running)?;
        let (rows, _) = self.terminal.size();
        let mut saw_rule = false;
        let mut lines = Vec::new();
        for row in (0..rows).rev() {
            let Ok(cells) = self.terminal.row_cells(row) else {
                continue;
            };
            if drawn_rule(&cells).is_some() {
                saw_rule = true;
                break;
            }
            lines.push(text_of(&cells));
        }
        lines.reverse();
        lines
            .iter()
            .any(|line| line.starts_with(menu_row))
            .then_some((lines, saw_rule))
    }

    /// Whether the running program shows a menu below its prompt: the row it
    /// draws under one (`menu_row`) is on the screen, and no rule of a prompt
    /// is below that row. Keeps holding every sender's write even in a short
    /// pane with no prompt rule in view or on the alternate screen.
    pub(super) fn menu_open(&self) -> bool {
        self.menu_region_lines().is_some()
    }

    /// Whether the running program shows its usage-limit menu below its
    /// prompt on the normal screen: a full-width prompt rule appears above
    /// the menu region, and `limit_menu_heading` appears above `menu_row`
    /// inside that region.
    #[must_use]
    pub fn limit_menu_open(&self) -> bool {
        if self.terminal.alternate_screen() {
            return false;
        }
        let Some(menu_row) = self.menu_row() else {
            return false;
        };
        let Some(heading) = self.limit_menu_heading() else {
            return false;
        };
        let Some((lines, true)) = self.menu_region_lines() else {
            return false;
        };
        let Some(menu_row_index) = lines.iter().rposition(|line| line.starts_with(menu_row)) else {
            return false;
        };
        lines[..menu_row_index]
            .iter()
            .any(|line| line.trim_start().starts_with(heading))
    }

    /// What `limit_menu_since_unix_ms` to publish on `published`. Keeps the
    /// timestamp stable while the menu stays open, and keeps the previously
    /// published value while the program is mid-synchronized-update so a
    /// partial redraw never flickers the state.
    pub(super) fn published_limit_menu_since(
        &self,
        published: &AgentRuntimeStateProjection,
    ) -> Option<u64> {
        if published.lifecycle != AgentRuntimeLifecycle::Running {
            return None;
        }
        let previous = self
            .published_agent_runtime_state
            .as_ref()
            .and_then(|previous| previous.limit_menu_since_unix_ms);
        if self.synchronized_update.is_open() {
            return previous;
        }
        self.limit_menu_open()
            .then(|| previous.unwrap_or_else(super::unix_ms_now))
    }

    /// Whether publishing now would change whether `limit_menu_since_unix_ms`
    /// is set from what was last published.
    pub(super) fn limit_menu_changed(&self) -> bool {
        let Some(published) = self.published_agent_runtime_state.as_ref() else {
            return false;
        };
        self.published_limit_menu_since(published).is_some()
            != published.limit_menu_since_unix_ms.is_some()
    }

    /// Notes that a person's key reached the PTY while the usage-limit menu
    /// was open (including mid-synchronized-update while it stays published),
    /// starting the quiet window during which the Host will not press Escape
    /// to close it.
    pub(super) fn note_limit_menu_person_key(&mut self, now: Instant) {
        let open = self.limit_menu_open()
            || (self.synchronized_update.is_open()
                && self
                    .published_agent_runtime_state
                    .as_ref()
                    .is_some_and(|state| state.limit_menu_since_unix_ms.is_some()));
        if open {
            self.last_limit_menu_key_at = Some(now);
        }
    }

    /// Whether a managed caller may write a single bare Escape at `now` to
    /// close the running provider's usage-limit menu. Refuses unless the
    /// settled screen shows that limit menu (never `/model` or another menu),
    /// no other dialog holds the keys, no person typed into the limit menu
    /// within [`LIMIT_MENU_PERSON_QUIET`], and no dismiss Escape was written
    /// within `LIMIT_MENU_DISMISS_COOLDOWN`.
    pub fn dismiss_limit_menu_admitted_at(
        &self,
        read: ProgramStatusRead,
        now: Instant,
    ) -> Result<(), DismissLimitMenuRefusal> {
        if self.synchronized_update.is_open()
            || !self.output_applied(read, now)
            || self.terminal_dialog_open()
            || !self.limit_menu_open()
        {
            return Err(DismissLimitMenuRefusal::NotOpen);
        }
        if self
            .last_limit_menu_key_at
            .is_some_and(|at| now.saturating_duration_since(at) < LIMIT_MENU_PERSON_QUIET)
        {
            return Err(DismissLimitMenuRefusal::PersonActive);
        }
        if self
            .last_limit_menu_dismiss_at
            .is_some_and(|at| now.saturating_duration_since(at) < LIMIT_MENU_DISMISS_COOLDOWN)
        {
            return Err(DismissLimitMenuRefusal::Cooldown);
        }
        Ok(())
    }

    /// Records that a guarded dismiss Escape reached the PTY at `now`.
    pub fn record_limit_menu_dismiss_written_at(&mut self, now: Instant) {
        self.last_limit_menu_dismiss_at = Some(now);
    }

    // Do not publish a transient gap during a synchronized repaint.
    pub(super) fn follow_drawn_dialog(&mut self, now: Instant, painted: bool) -> bool {
        let was_open = self.drawn_dialog.is_some();
        if self.synchronized_update.is_open() {
            return false;
        }
        let provider = self.drawn_provider();
        if !painted && was_open && provider == Some(AgentProvider::OhMyPi) {
            return false;
        }
        let editor = provider.and_then(CliEditor::for_provider);
        let kind = if provider == Some(AgentProvider::OhMyPi)
            && !self.terminal.cursor_visible()
            && self.terminal.bracketed_paste()
            && !self.terminal.alternate_screen()
        {
            super::omp_dialog::read(self.terminal.size(), self.terminal.cursor_position(), |i| {
                self.editor_row(i)
            })
        } else {
            editor.and_then(|editor| editor.dialog_kind(self))
        };
        self.expire_dialog_repaint(now);
        if let Some(kind) = kind {
            self.drawn_dialog = Some(DrawnDialog {
                kind,
                since: self.drawn_dialog.map_or(now, |dialog| dialog.since),
                repaint: None,
            });
        } else if editor.is_some_and(|editor| editor.repainting_dialog(self))
            && let Some(dialog) = &mut self.drawn_dialog
        {
            // Ink clears and redraws the entire box on each spinner tick.
            // A partial repaint cannot start a wait or reset its grace.
            dialog.repaint.get_or_insert(now);
        } else {
            self.drawn_dialog = None;
        }
        was_open != self.drawn_dialog.is_some()
    }

    pub(super) fn drawn_dialog_kind(&self) -> Option<ProgramStatusBlockedKind> {
        self.drawn_dialog().map(|dialog| dialog.kind)
    }

    pub(super) fn drawn_dialog_repainting(&self) -> bool {
        self.drawn_dialog
            .is_some_and(|dialog| dialog.repaint.is_some())
    }

    pub(super) fn expire_dialog_repaint(&mut self, now: Instant) {
        if let Some(start) = self.drawn_dialog.and_then(|d| d.repaint)
            && now.saturating_duration_since(start) >= LINE_SETTLE
        {
            self.drawn_dialog = None;
        }
    }

    pub(super) fn drawn_editor(&self) -> Option<(AgentProvider, CliEditor)> {
        let provider = self.drawn_provider()?;
        Some((provider, CliEditor::for_provider(provider)?))
    }

    fn drawn_provider(&self) -> Option<AgentProvider> {
        let provider = self.current_agent_provider()?;
        (Some(provider) == self.launch_provider && self.reads_drawn_dialog()).then_some(provider)
    }

    fn reads_drawn_dialog(&self) -> bool {
        self.running_agent().is_some()
            && !self.provider_reports_turns()
            && self.program_state().is_none()
    }

    fn drawn_dialog(&self) -> Option<DrawnDialog> {
        self.drawn_dialog.filter(|_| self.reads_drawn_dialog())
    }

    /// Whether the program reports (OSC 7501 `blocked`) or draws a dialog
    /// that holds the terminal's keys, including the confirmation a
    /// provider shows after its sign-in until the person's answer settles or
    /// an unreported startup dialog currently shown on screen
    /// (`startup_dialog_open`). A sender's write waits (`dialog_holds_keys`),
    /// and a bare Enter answers it
    /// (`submitted_input`).
    #[must_use]
    pub fn terminal_dialog_open(&self) -> bool {
        self.program_reports_blocked()
            || self.sign_in_confirmation_holds_keys()
            || self.drawn_dialog().is_some()
            || self.startup_dialog_open()
    }

    /// Whether a dialog is open and no key that may have answered or
    /// dismissed it reached the terminal since it opened: a submit, Escape, a
    /// key that answered it, Ctrl+C or the Host's own answer. A key written
    /// now, on a settled read, is then surely that dialog's, as it is once
    /// the program named the next dialog that waited behind the one answered.
    /// Keys that only choose in it, such as an arrow, keep it so.
    /// A provider's confirmation after its sign-in never awaits one this
    /// way: no program report says it is still drawn, and only the answer
    /// the Host sees closes it (`SignInConfirmation`), so a key that answers
    /// nothing there would close it for the Host alone.
    pub(super) fn dialog_awaits_its_answer(&self) -> bool {
        !self.sign_in_confirmation_holds_keys()
            && ((self.program_reports_blocked() && self.program_status.dialog_unanswered())
                || self.startup_dialog_unanswered())
    }

    fn agent_exited(&self) -> bool {
        self.agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Exited)
    }

    /// Whether an unreported startup dialog is currently shown on screen.
    pub(super) fn startup_dialog_open(&self) -> bool {
        matches!(self.startup_dialog, StartupDialogState::Open { .. }) && !self.agent_exited()
    }

    /// Whether an unreported startup dialog is open and no key that may have
    /// answered or dismissed it reached the terminal yet.
    pub(super) fn startup_dialog_unanswered(&self) -> bool {
        matches!(
            self.startup_dialog,
            StartupDialogState::Open { answered: None }
        ) && !self.agent_exited()
    }

    fn startup_dialog_due(&self) -> bool {
        self.startup_dialog_open()
    }

    fn shows_startup_dialog(&self) -> bool {
        if self.output_stopped
            || self.output_seq == 0
            || self.recovered_history_boundary.is_some()
            || self.agent_exited()
            || self.past_startup_dialog
            || self.program_status_past_start()
        {
            return false;
        }
        let Some(matches_screen) = self.startup_dialog_matcher() else {
            return false;
        };
        matches_screen(&self.screen_contents())
    }

    /// Updates the unreported startup dialog state from the current screen
    /// once any synchronized update frame is complete. Returns whether the
    /// dialog opened or closed.
    pub(super) fn follow_startup_dialog(&mut self, screen_changed: bool) -> bool {
        if self.program_status_past_start() {
            self.past_startup_dialog = true;
        }
        let shown = if self.output_stopped
            || self.output_seq == 0
            || self.recovered_history_boundary.is_some()
            || self.agent_exited()
            || self.past_startup_dialog
        {
            false
        } else if self.synchronized_update.is_open() || !screen_changed {
            return false;
        } else {
            self.shows_startup_dialog()
        };
        match (self.startup_dialog, shown) {
            (StartupDialogState::Closed, true) => {
                self.startup_dialog = StartupDialogState::Open { answered: None };
                true
            }
            (StartupDialogState::Open { .. }, false) => {
                self.startup_dialog = StartupDialogState::Closed;
                if !self.program_reports_blocked()
                    && !self.sign_in_confirmation_holds_keys()
                    && self.drawn_dialog().is_none()
                {
                    self.acknowledge_controller_submit(InputAcknowledgement::DialogClosed);
                }
                true
            }
            _ => false,
        }
    }

    /// If a key marked the startup dialog answered (for example a stray
    /// character ignored by the menu) and the dialog is still visibly drawn
    /// after its grace, restore it to unanswered so a real answer key later
    /// does not stick as an unsubmitted draft.
    pub(super) fn settle_startup_dialog(&mut self, now: Instant) {
        if let StartupDialogState::Open { answered } = &mut self.startup_dialog
            && grace_over(*answered, now)
        {
            *answered = None;
        }
    }

    pub(super) fn mark_startup_dialog_answered(&mut self, now: Instant) {
        if let StartupDialogState::Open { answered } = &mut self.startup_dialog {
            *answered = Some(now);
        }
    }

    pub(super) fn close_startup_dialog(&mut self) {
        self.startup_dialog = StartupDialogState::Closed;
    }

    /// Whether the confirmation of a sign-in holds the keys of the running
    /// agent. An agent that exited took it along.
    pub(super) fn sign_in_confirmation_holds_keys(&self) -> bool {
        self.sign_in_confirmation != SignInConfirmation::Closed
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
    }

    // No hook can follow an omp selector with an answerable request.
    // The live controls or a blocked report from its own running turn
    // suffice, even before the first editor of a launch brief appears.
    pub(super) fn omp_dialog_due(&self, now: Instant) -> bool {
        self.current_agent_provider() == Some(AgentProvider::OhMyPi)
            && (self.drawn_dialog().is_some()
                || (self.program_reports_blocked()
                    && self.program_work_rest(now).is_some()
                    && self.program_status.root().is_some_and(|status| {
                        matches!(
                            status.blocked_kind,
                            Some(
                                ProgramStatusBlockedKind::Question
                                    | ProgramStatusBlockedKind::Permission
                            )
                        )
                    })))
    }

    /// Whether a dialog is due to be raised at `now`.
    pub(super) fn terminal_dialog_due(&self, now: Instant) -> bool {
        self.sign_in_confirmation_holds_keys()
            || self.startup_dialog_due()
            || self.omp_dialog_due(now)
            || grace_over(self.dialog_grace_started(), now)
    }

    /// The program reports itself working. A confirmation the person
    /// answered is closed: their key started a turn, as Claude Code's retry
    /// of a turn that failed on its sign-in, and that turn's reports and
    /// rest settle the Enter.
    pub(super) fn program_works_past_sign_in_confirmation(&mut self) {
        if matches!(self.sign_in_confirmation, SignInConfirmation::Answered(_)) {
            self.sign_in_confirmation = SignInConfirmation::Closed;
        }
    }

    /// An answered confirmation whose grace passed with the program not
    /// working is closed, and the Enter that answered it was taken up. One
    /// the program still reports itself working past stays until it rests,
    /// or until the turn's reports close it. One the program still reports
    /// its own dialog over waits for that rest.
    pub(super) fn settle_sign_in_confirmation(&mut self, now: Instant) {
        let SignInConfirmation::Answered(answered_at) = self.sign_in_confirmation else {
            return;
        };
        if !grace_over(Some(answered_at), now)
            || self.program_state() == Some(ProgramStatusState::Working)
        {
            return;
        }
        self.sign_in_confirmation = SignInConfirmation::Closed;
        if !self.program_reports_blocked() {
            self.acknowledge_controller_submit(InputAcknowledgement::DialogClosed);
        }
    }

    /// When the open dialog's grace started: when the program reported it,
    /// or when a provider attention cleared after that.
    fn dialog_grace_started(&self) -> Option<Instant> {
        let reported = self.program_status.blocked_since().or_else(|| {
            let dialog = self.drawn_dialog()?;
            // Never first raise a wait on an incomplete repaint.
            if let Some(start) = dialog.repaint
                && !grace_over(Some(dialog.since), start)
            {
                return None;
            }
            Some(dialog.since)
        })?;
        Some(
            self.provider_attention_cleared_at
                .map_or(reported, |cleared| reported.max(cleared)),
        )
    }

    /// The person's submit, bare Escape or a key the dialog took as its
    /// answer (`key_the_dialog_takes`) reached the program while it
    /// reported a dialog open: it may have answered or dismissed it, and the
    /// program may already show the next one under the same report. The
    /// dialog still reported waits its grace again from `now`, so a raised
    /// wait ends with the next publish. Keys that only choose in the dialog,
    /// such as an arrow moving its selection, change nothing: the person is
    /// still answering the same dialog, and ending its wait would raise it
    /// again as a new episode once they pause. Either key answers the
    /// confirmation of a sign-in too, which stays raised until that settles
    /// (`SignInConfirmation::Answered`), and a question the provider asks as
    /// it starts.
    pub(super) fn person_answered_dialog(&mut self, now: Instant) {
        self.program_status.restart_dialog(now);
        if let Some(dialog) = &mut self.drawn_dialog {
            dialog.since = now;
        }
        self.past_start_question = true;
        self.mark_startup_dialog_answered(now);
        if self.sign_in_confirmation != SignInConfirmation::Closed {
            self.sign_in_confirmation = SignInConfirmation::Answered(now);
        }
    }

    /// Notes, before the fold publishes `next`, when a provider attention
    /// cleared.
    pub(super) fn follow_provider_attention(
        &mut self,
        next: &AgentRuntimeStateProjection,
        now: Instant,
    ) {
        let cleared = next.attention == AgentRuntimeAttention::None
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|current| current.attention != AgentRuntimeAttention::None);
        if cleared {
            self.provider_attention_cleared_at = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_is_due_only_after_its_grace() {
        let opened = Instant::now();
        let due = opened + TERMINAL_DIALOG_GRACE;
        assert!(!grace_over(None, due));
        assert!(!grace_over(Some(opened), due - Duration::from_millis(1)));
        assert!(grace_over(Some(opened), due));
    }
}
