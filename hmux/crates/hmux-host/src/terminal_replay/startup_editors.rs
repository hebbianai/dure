//! Startup belongs to the process, not to a sender or a particular screen.
//! Once an editor has started, ordinary draft and dialog guards suffice.
use super::left_message::PasteEditor;
use super::line_reading::{LINE_SETTLE, SteadyLooks};
use super::{AgentProvider, TerminalReplay};
use crate::local_protocol::AgentRuntimeLifecycle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Frame {
    Ready,
    Settling,
    Loading,
    Unknown,
    Blocked,
    NoModel,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Startup {
    pub(super) started: bool,
    frame: Option<Frame>,
    drawn: SteadyLooks,
}

impl TerminalReplay {
    pub(super) fn starting_editor(&self) -> Option<AgentProvider> {
        if self.line_view.startup.started
            || self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Exited)
        {
            return None;
        }
        match self.paste_editor() {
            Some(PasteEditor::Startup(agent)) => Some(agent),
            _ => None,
        }
    }

    pub(super) fn startup_without_model(&self) -> bool {
        !self.synchronized_update.is_open()
            && self
                .starting_editor()
                .is_some_and(|agent| self.startup_frame(agent) == Frame::NoModel)
    }

    pub(super) fn note_startup_submit(&mut self) {
        // A shell can retain the previous conversation's identity.
        if self
            .agent_identity
            .as_ref()
            .is_some_and(|id| id.agent.is_none())
        {
            return;
        }
        if let Some(agent) = self.starting_editor()
            && !matches!(self.startup_frame(agent), Frame::Blocked | Frame::NoModel)
        {
            self.line_view.startup.started = true;
        }
    }

    pub(super) fn observe_startup_frame(&mut self, agent: AgentProvider, now: Instant) {
        // A slow process has no layout to time before its first output.
        if self.last_output_at.is_none() {
            return;
        }
        let frame = if self.has_unsubmitted_controller_draft() {
            Frame::Blocked
        } else {
            self.startup_frame(agent)
        };
        let startup = &mut self.line_view.startup;
        if startup.frame != Some(frame) {
            startup.frame = Some(frame);
            startup.drawn = SteadyLooks::default();
        }
        startup.started = match frame {
            Frame::Ready => true,
            Frame::Settling => startup.drawn.seen_for(true, LINE_SETTLE, now),
            Frame::Loading => startup.drawn.seen_for(true, Duration::from_secs(15), now),
            Frame::Unknown => startup.drawn.seen_for(true, Duration::from_secs(3), now),
            Frame::Blocked | Frame::NoModel => false,
        };
    }

    fn startup_frame(&self, agent: AgentProvider) -> Frame {
        if self.has_open_provider_prompt()
            || self.dialog_holds_keys()
            || self.agent_startup_gate().is_some()
            || self.start_held()
        {
            return Frame::Blocked;
        }
        let (row, col) = self.terminal.cursor_position();
        match agent {
            AgentProvider::Kimi => self.kimi_frame(row),
            AgentProvider::OhMyPi => self.omp_frame(row, col),
            AgentProvider::Copilot => self.copilot_frame(row, col),
            AgentProvider::Pi => self.pi_frame(row),
            _ => None,
        }
        .unwrap_or(Frame::Unknown)
    }

    // Only the cursor's row can select a numbered option. Earlier rows
    // may be a transcript, even directly above the editor.
    pub(super) fn editor_choice(&self) -> bool {
        let Some(PasteEditor::Startup(agent)) = self.paste_editor() else {
            return false;
        };
        let (row, _) = self.terminal.cursor_position();
        let Some(line) = self.editor_row(row) else {
            return false;
        };
        let line = line.trim();
        if let Some(option) = line.strip_prefix("❯ ") {
            let label = option.trim_start_matches(|c: char| c.is_ascii_digit());
            return label.len() < option.len()
                && (label.starts_with(". ") || label.starts_with(") "));
        }
        // Kimi leaves the cursor on the bottom rule of its picker.
        if agent == AgentProvider::Kimi
            && line.starts_with('─')
            && line.trim_matches('─').is_empty()
        {
            return (0..row)
                .rev()
                .filter_map(|r| self.editor_row(r))
                .take_while(|s| !s.trim_start().starts_with('─'))
                .any(|s| s.trim_start().starts_with("↑↓ "));
        }
        agent == AgentProvider::Pi && line.starts_with(">  ") && line.ends_with(['?', '？'])
    }

    // Kimi 2.11.1 already accepts a configured first paint. Without a
    // model the directory stands first and there is no token budget.
    fn kimi_frame(&self, row: u16) -> Option<Frame> {
        let line = self.editor_row(row)?;
        if !line.starts_with(" │ >") || !line.trim_end().ends_with('│') {
            let screen = self.screen_contents();
            let loading = screen.trim();
            return (!loading.contains('\n') && loading.starts_with(|c| matches!(c, '⠁'..='⣿')))
                .then_some(Frame::Loading);
        }
        let footer = self.editor_row(row.checked_add(2)?)?;
        let path = footer.trim_start();
        let status = self.editor_row(row.checked_add(3)?)?;
        let directory_first = path.starts_with(['~', '/', '\\'])
            || path.get(1..).is_some_and(|rest| rest.starts_with(":\\"));
        if directory_first {
            // With no model, only a right-aligned tip follows the path.
            // The budget-free counter also ends one cell from the right.
            let extra_field = path.trim_end().contains("  ") && path.ends_with("  ");
            return (!extra_field
                && status.ends_with(": 0% ")
                && status.split_whitespace().count() == 2)
                .then_some(Frame::NoModel);
        }
        (!path.is_empty()).then_some(Frame::Ready)
    }

    // omp 19.8.15 can prepaint a cached model. The context gauge and
    // composer must stand together through initialization.
    fn omp_frame(&self, row: u16, col: u16) -> Option<Frame> {
        let line = self.editor_row(row)?;
        let body = line.strip_prefix("╰─")?;
        let bar = self.editor_row(row.checked_sub(1)?)?;
        if col != 3 || !self.terminal.cursor_visible() {
            return None;
        }
        let shortcut = body.starts_with("   ") && body.trim_start().starts_with("⇧⇥");
        if !body.trim().is_empty()
            && !shortcut
            && !super::cli_editors::painted(self, row).is_some_and(|(cells, cursor)| {
                cursor.is_none() && cells.get(3..).is_some_and(super::cli_editors::hint)
            })
        {
            return None;
        }
        let (_, gauge) = bar.rsplit_once('▶')?;
        let (usage, _) = gauge.split_once('%')?;
        usage
            .ends_with(|c: char| c.is_ascii_digit())
            .then_some(Frame::Settling)
    }

    fn between_rules(&self, row: u16) -> bool {
        let rule = "─".repeat(self.terminal.size().1.into());
        [row.checked_sub(1), row.checked_add(1)]
            .into_iter()
            .all(|edge| edge.and_then(|r| self.editor_row(r)).as_deref() == Some(rule.as_str()))
    }

    // Pi 1.12.0 draws both rules and the model before its submit handler.
    fn pi_frame(&self, row: u16) -> Option<Frame> {
        if !self.between_rules(row) {
            return None;
        }
        let status = self.editor_row(row.checked_add(3)?)?;
        let (_, capacity) = status.split_once("%/")?;
        let limit = capacity.split_whitespace().next()?;
        if limit == "0" {
            return (status.split_whitespace().next_back() == Some("unknown"))
                .then_some(Frame::NoModel);
        }
        (limit.starts_with(|c: char| c.is_ascii_digit())
            && self.cursor_row().ok()?.at_launch_prompt(AgentProvider::Pi))
        .then_some(Frame::Settling)
    }

    // Copilot 1.0.129 names the model during policy loading. A separate
    // mode strip confirms readiness. Narrow and custom strips are ambiguous.
    fn copilot_frame(&self, row: u16, col: u16) -> Option<Frame> {
        let line = self.editor_row(row)?;
        if !line.starts_with('❯') || !self.between_rules(row) {
            return None;
        }
        let status = self.editor_row(row.checked_add(2)?)?;
        let status = status.trim();
        if status.starts_with(['●', '◉', '◎', '○']) {
            return Some(Frame::Loading);
        }
        (col == 2
            && self.terminal.cursor_visible()
            && line.trim_end() == "❯"
            && status.contains(" · ")
            && status.contains("  "))
        .then_some(Frame::Ready)
    }
}
