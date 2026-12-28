//! First-byte checks for programs whose empty input appears before submission
//! works. Keep them out of paste recovery: once admitted, the original Enter
//! is the only Enter, including for a brief and while the program is working.
use super::{AgentProvider, TerminalReplay};
use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeStateSource};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Frame {
    Ready,
    Blocked,
    Unknown,
    Settling,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Startup {
    pub(super) submitted: Option<AgentProvider>,
    layout: Option<(AgentProvider, Frame)>,
    drawn: super::line_reading::SteadyLooks,
    settled: bool,
}

impl TerminalReplay {
    pub(super) fn observe_startup_frame(&mut self, agent: AgentProvider, now: Instant) {
        let frame = self.startup_frame(agent);
        let settle = match frame {
            Frame::Settling => super::line_reading::LINE_SETTLE,
            _ => Duration::from_secs(3),
        };
        let startup = &mut self.line_view.startup;
        if startup.layout != Some((agent, frame)) {
            startup.layout = Some((agent, frame));
            startup.drawn = Default::default();
        }
        startup.settled = startup.drawn.seen_for(
            matches!(frame, Frame::Unknown | Frame::Settling),
            settle,
            now,
        );
    }

    pub(super) fn startup_finished(&self, agent: AgentProvider) -> bool {
        self.line_view.startup.submitted == Some(agent)
            || self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.activity == AgentRuntimeActivity::Working
                    && state.source == AgentRuntimeStateSource::ProviderEvent
            })
    }

    pub(super) fn startup_ready(&self, agent: AgentProvider) -> bool {
        let startup = &self.line_view.startup;
        match self.startup_frame(agent) {
            Frame::Ready => true,
            Frame::Blocked => false,
            frame => startup.layout == Some((agent, frame)) && startup.settled,
        }
    }

    fn startup_frame(&self, agent: AgentProvider) -> Frame {
        if !self.keys_reach_line_editor() || self.menu_open() || self.agent_startup_gate().is_some()
        {
            return Frame::Blocked;
        }
        let (row, col) = self.terminal.cursor_position();
        let frame = match agent {
            AgentProvider::Kimi => self.kimi_frame(row, col),
            AgentProvider::OhMyPi => self.omp_frame(row, col),
            AgentProvider::Copilot => self.copilot_frame(row, col),
            AgentProvider::Pi => self.pi_frame(row),
            _ => None,
        };
        // A selected, numbered choice can sit just above an otherwise
        // usable editor. A lone prompt glyph is not a choice.
        if (row.saturating_sub(6)..row)
            .any(|r| self.editor_row(r).as_deref().is_some_and(selected_choice))
        {
            return Frame::Blocked;
        }
        if let Some(frame) = frame {
            return frame;
        }
        // Only time with an unfamiliar, nonblank layout counts. A picker,
        // a question or an empty terminal is never a custom status line.
        let screen = self.screen_contents();
        if screen.trim().is_empty()
            || screen.lines().map(str::trim).any(|line| {
                line.strip_prefix(['❯', '▶'])
                    .is_some_and(|s| !s.trim().is_empty())
                    || line.starts_with(|c| matches!(c, '⠀'..='⣿'))
                    || line.ends_with(['?', '？'])
            })
        {
            Frame::Blocked
        } else {
            Frame::Unknown
        }
    }

    // Kimi Code 2.11.1 draws the directory and a percentage even with
    // no LLM. The model precedes the directory by two cells. A custom
    // footer may omit that field but still draw the model's token budget.
    fn kimi_frame(&self, row: u16, col: u16) -> Option<Frame> {
        let line = self.editor_row(row)?;
        let body = line.strip_prefix(" │ >")?;
        if col != 5 || body.trim() != "│" {
            return Some(Frame::Blocked);
        }
        let border = "─".repeat(usize::from(self.terminal.size().1.checked_sub(4)?));
        if self.editor_row(row.checked_sub(1)?)?.trim_end() != format!(" ╭{border}╮")
            || self.editor_row(row.checked_add(1)?)?.trim_end() != format!(" ╰{border}╯")
        {
            return None;
        }
        let footer = self.editor_row(row.checked_add(2)?)?;
        let footer = footer.trim();
        let directory = |s: &str| {
            s.starts_with(['~', '/', '\\'])
                || s.get(1..).is_some_and(|rest| rest.starts_with(":\\"))
        };
        if let Some((model, path)) = footer.split_once("  ")
            && !directory(model)
            && directory(path)
        {
            return Some(Frame::Ready);
        }
        let status = self.editor_row(row.checked_add(3)?)?;
        let status = status.trim_end();
        if status.ends_with('%') || (status.is_empty() && directory(footer)) {
            return Some(Frame::Blocked);
        }
        let (_, budget) = status.rsplit_once("% (")?;
        let (used, limit) = budget.strip_suffix(')')?.split_once('/')?;
        (used.starts_with(|c: char| c.is_ascii_digit())
            && limit.starts_with(|c: char| c.is_ascii_digit()))
        .then_some(Frame::Ready)
    }

    // omp 19.8.15 prepaints the model and directory from its cache. The
    // live context gauge fills in later. It too can be cached, so require
    // the empty composer to stand through the bootstrap interval.
    fn omp_frame(&self, row: u16, col: u16) -> Option<Frame> {
        let line = self.editor_row(row)?;
        let body = line.strip_prefix("╰─")?;
        let bar = self.editor_row(row.checked_sub(1)?)?;
        // A resumed reply suggestion starts at the cursor. The ordinary
        // right-aligned shortcut leaves the first cells empty.
        let shortcut = body.starts_with("   ") && body.trim_start().starts_with("⇧⇥");
        if col != 3
            || !self.terminal.cursor_visible()
            || bar.trim().is_empty()
            || (!body.trim().is_empty()
                && !shortcut
                && !super::cli_editors::painted(self, row).is_some_and(|(cells, cursor)| {
                    cursor.is_none() && cells.get(3..).is_some_and(super::cli_editors::hint)
                }))
        {
            return Some(Frame::Blocked);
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

    // Pi 1.12.0 paints both rules and the model before it installs the
    // submit handler. Wait through the startup redraw. A zero context
    // window is the unconfigured editor, even when a banner has appeared.
    fn pi_frame(&self, row: u16) -> Option<Frame> {
        if !self.between_rules(row) {
            return None;
        }
        if !self.cursor_row().ok()?.at_launch_prompt(AgentProvider::Pi) {
            return Some(Frame::Blocked);
        }
        if !self.terminal.bracketed_paste()
            && self.terminal.cursor_visible()
            && self.terminal.size().0.saturating_sub(row) < 4
        {
            return Some(Frame::Ready);
        }
        let status = self.editor_row(row.checked_add(3)?)?;
        let (_, capacity) = status.split_once("%/")?;
        let limit = capacity.split_whitespace().next()?;
        if limit == "0" {
            return Some(Frame::Blocked);
        }
        if !limit.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let drawn = (0..row.saturating_sub(1))
            .any(|r| self.editor_row(r).is_some_and(|s| !s.trim().is_empty()));
        Some(if drawn {
            Frame::Settling
        } else {
            Frame::Unknown
        })
    }

    // Copilot 1.0.129 can name the model while account policy is still
    // loading. Wait for the split mode strip with a separate model column.
    fn copilot_frame(&self, row: u16, col: u16) -> Option<Frame> {
        let line = self.editor_row(row)?;
        if !line.starts_with('❯') || !self.between_rules(row) {
            return None;
        }
        if col != 2 || line.trim_end() != "❯" || !self.terminal.cursor_visible() {
            return Some(Frame::Blocked);
        }
        let status = self.editor_row(row.checked_add(2)?)?;
        let status = status.trim();
        Some(if status.starts_with(['●', '◉', '◎', '○']) {
            Frame::Blocked
        } else if !status.contains(" · ") {
            Frame::Unknown
        } else if status.contains("  ") {
            Frame::Ready
        } else {
            Frame::Blocked
        })
    }
}

fn selected_choice(line: &str) -> bool {
    let Some(option) = line.trim_start().strip_prefix(['❯', '▶', '>']) else {
        return false;
    };
    let option = option.trim_start();
    let label = option.trim_start_matches(|c: char| c.is_ascii_digit());
    label.len() < option.len() && (label.starts_with(". ") || label.starts_with(") "))
}
