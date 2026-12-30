//! What a Chat parent's conversation holds of one child Run's outcomes. A
//! Chat parent keeps at most one notice of its children's outcomes waiting
//! in its queue: each child in it once, with its newest outcome. This record
//! is that child's part: the outcome its parent heard last, and the one that
//! waits in the notice, with the words the notice says about it.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    AgentClientMessageIdV1, AgentIdV1, AgentInteractionSessionIdV1, AgentNoticeKindV1,
    AgentNoticePartV1, AgentNoticeV1, ChildOutcomeV1, DomainStoreErrorV1,
    MAX_AGENT_NOTICE_PARTS_V1, MAX_AGENT_TIMELINE_TEXT_BYTES_V1, OperationIdV1,
};

/// How much of a notice the children's sections may take. One child's
/// section is about a kilobyte; past this, the rest are only named.
const SECTIONS_BYTES: usize = 64 * 1024;
/// Space reserved for the omitted-sections footer so combined messages always
/// fit within `SECTIONS_BYTES` (which matches orchestration's markdown limit).
const TAIL_RESERVE: usize = 160;
/// How many children the notice's first line names.
const NAMED_CHILDREN: usize = 32;
const SECTION_BREAK: &str = "\n---\n\n";

/// One child's outcome and rendered section in a combined notice.
#[derive(Clone, Copy, Debug)]
pub struct ChildResultSummaryPart<'a> {
    pub name: &'a str,
    pub outcome: ChildOutcomeV1,
    pub markdown: &'a str,
}

pub const CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1: u16 = 1;

/// Stable identity for an outcome, including when a dropped Chat input
/// goes to a terminal. Only a Session parent includes its workspace.
pub fn child_result_digest(
    run: &OperationIdV1,
    parent: &str,
    workspace: Option<&str>,
    marker: &str,
) -> String {
    let mut hash = Sha256::new();
    for value in [Some(run.as_str()), Some(parent), workspace, Some(marker)]
        .into_iter()
        .flatten()
    {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
    hash.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One child Run's part in its Chat parent's notices.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildResultNoticeV1 {
    pub schema_version: u16,
    /// The child Run.
    pub operation_id: OperationIdV1,
    /// The parent's conversation.
    pub interaction_session_id: AgentInteractionSessionIdV1,
    /// The newest outcome the parent heard: taken into a turn, or withdrawn
    /// from the queue by a person.
    pub heard: Option<String>,
    /// The newest finished turn the parent heard, which a wait the child's
    /// terminal raises after it does not replace. Before the first one, the
    /// loss of the first prompt it heard, so that is told once.
    pub heard_turn: Option<String>,
    /// The outcome that waits in the parent's queued notice.
    pub pending: Option<ChildResultPendingNoticeV1>,
    /// The last outcome a notice gave the parent, with the notice that did.
    /// A steered notice the provider dropped when the person stopped its
    /// turn puts it back to wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_part: Option<ChildResultPendingNoticeV1>,
    pub updated_at_ms: i64,
}

/// A child's outcome waiting in its parent's queued notice.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildResultPendingNoticeV1 {
    /// Distinguishes the outcome from every other one of the same Run.
    pub marker: String,
    pub outcome: ChildOutcomeV1,
    /// The notice that holds it.
    pub input_id: AgentClientMessageIdV1,
    /// The child Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentIdV1>,
    /// The child's name, for the notice's first line.
    pub name: String,
    /// What the notice tells the parent about this outcome.
    pub markdown: String,
}

impl ChildResultNoticeV1 {
    /// The waiting outcome was heard: taken into a turn, or withdrawn.
    pub fn hear_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.keep_heard(&pending.marker, pending.outcome);
        self.heard = Some(pending.marker.clone());
        self.heard_part = Some(pending);
    }

    /// An outcome that counts as heard without being sent in a Chat notice
    /// (already delivered on its own, read in a terminal, or old news). It
    /// records no notice in `heard_part`, so stopping a turn that carried
    /// another child's notice never brings it back (#2425).
    pub fn hear_without_notice(&mut self, marker: String, outcome: ChildOutcomeV1) {
        self.pending = None;
        self.keep_heard(&marker, outcome);
        self.heard = Some(marker);
        self.heard_part = None;
    }

    fn keep_heard(&mut self, marker: &str, outcome: ChildOutcomeV1) {
        if outcome == ChildOutcomeV1::TurnCompleted || marker.starts_with("first_prompt:") {
            self.heard_turn = Some(marker.to_owned());
        }
    }

    /// The outcome one of these notices gave the parent was dropped before
    /// the parent read it, so it waits again, unless a newer one waits.
    /// Returns whether it does.
    pub fn unhear(&mut self, dropped: &[AgentClientMessageIdV1]) -> bool {
        // A steer its pass recorded and had not yet heard when the turn
        // stopped: it waits, in no notice now.
        if let Some(pending) = &mut self.pending {
            if !dropped.contains(&pending.input_id) {
                return false;
            }
            pending.input_id = dropped_input_id(&pending.input_id);
            return true;
        }
        let Some(part) = &self.heard_part else {
            return false;
        };
        if !dropped.contains(&part.input_id) || self.heard.as_ref() != Some(&part.marker) {
            return false;
        }
        self.heard = None;
        if self.heard_turn.as_ref() == Some(&part.marker) {
            self.heard_turn = None;
        }
        // It is in no notice now: the next one to the parent holds it.
        self.pending = self.heard_part.take().map(|mut part| {
            part.input_id = dropped_input_id(&part.input_id);
            part
        });
        true
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        if self.schema_version != CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1 {
            return invalid("schemaVersion", "must be 1");
        }
        if self.updated_at_ms < 0 {
            return invalid("updatedAtMs", "must be nonnegative");
        }
        for pending in [&self.pending, &self.heard_part].into_iter().flatten() {
            pending.validate()?;
        }
        Ok(())
    }
}

impl ChildResultPendingNoticeV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        let texts = [&self.marker, &self.name, &self.markdown];
        if texts
            .iter()
            .any(|text| text.is_empty() || text.contains('\0'))
            || texts.iter().map(|text| text.len()).sum::<usize>() > MAX_AGENT_TIMELINE_TEXT_BYTES_V1
        {
            return invalid("pending", "must be bounded, nonempty text");
        }
        Ok(())
    }
}

/// Where a part a provider dropped is recorded until a notice holds it
/// again: an ID no input is sent under.
fn dropped_input_id(id: &AgentClientMessageIdV1) -> AgentClientMessageIdV1 {
    AgentClientMessageIdV1::new(format!("{id}-dropped")).unwrap_or_else(|_| id.clone())
}

/// The notice that holds these parts' waiting outcomes, and the words the
/// parent reads: `None` when none of them waits. Parts are listed by name,
/// and the same set of outcomes always has the same revision.
pub fn child_results_notice(parts: &[&ChildResultNoticeV1]) -> Option<(AgentNoticeV1, String)> {
    let mut waiting: Vec<_> = parts
        .iter()
        .filter_map(|part| Some((&part.operation_id, part.pending.as_ref()?)))
        .collect();
    if waiting.is_empty() {
        return None;
    }
    waiting.sort_by(|(left_run, left), (right_run, right)| {
        (&left.name, left_run).cmp(&(&right.name, right_run))
    });
    let mut revision = Sha256::new();
    for (run, pending) in &waiting {
        for value in [run.as_str(), pending.marker.as_str()] {
            revision.update((value.len() as u64).to_be_bytes());
            revision.update(value.as_bytes());
        }
    }
    let revision: String = revision.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let entries: Vec<_> = waiting.iter().map(|(_, pending)| *pending).collect();
    let notice = AgentNoticeV1 {
        kind: AgentNoticeKindV1::ChildResults,
        parts: entries
            .iter()
            .take(MAX_AGENT_NOTICE_PARTS_V1)
            .map(|pending| AgentNoticePartV1 {
                agent_id: pending.agent_id.clone(),
                name: pending.name.clone(),
                outcome: pending.outcome,
            })
            .collect(),
        revision,
        sender: None,
        stopped_by: None,
        provider: None,
        from_provider: None,
        summary: None,
    };
    Some((notice, notice_text(&entries)))
}

/// Formats one or more child outcomes into `(title, markdown)` using the shared
/// grouping, section breaks, and length budget.
///
/// For a single child, `title` is `"{name} {phrase}"` (bounded to
/// `max_title_bytes`) and `markdown` is that child's own section. For several
/// children, `title` and the first line of `markdown` group children by what
/// became of them, followed by each child's section up to `max_markdown_bytes`.
pub fn child_results_summary(
    entries: &[ChildResultSummaryPart<'_>],
    max_title_bytes: usize,
    max_markdown_bytes: usize,
) -> (String, String) {
    if let [only] = entries {
        let title = truncate_utf8(
            &format!("{} {}", only.name, only.outcome.phrase()),
            max_title_bytes,
        );
        return (title, only.markdown.to_owned());
    }
    let header = summary_line(entries, entries.len().min(NAMED_CHILDREN));
    let title = bounded_summary_title(entries, max_title_bytes);
    let mut text = format!("{header}\n");
    let mut left_out = 0;
    for (index, entry) in entries.iter().enumerate() {
        let reserve = if left_out > 0 || index + 1 < entries.len() {
            TAIL_RESERVE
        } else {
            0
        };
        if text.len() + SECTION_BREAK.len() + entry.markdown.len() + reserve > max_markdown_bytes {
            left_out += 1;
            continue;
        }
        text.push_str(SECTION_BREAK);
        text.push_str(entry.markdown);
    }
    if left_out > 0 {
        text.push_str(SECTION_BREAK);
        text.push_str(&format!(
            "{left_out} more are left out for length. `dure wait --children any` says where each child stands.\n"
        ));
    }
    (title, text)
}

fn summary_line(entries: &[ChildResultSummaryPart<'_>], named_limit: usize) -> String {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for entry in entries.iter().take(named_limit) {
        let phrase = entry.outcome.phrase();
        match groups.iter_mut().find(|(group, _)| *group == phrase) {
            Some((_, names)) => names.push(entry.name),
            None => groups.push((phrase, vec![entry.name])),
        }
    }
    let mut line: Vec<String> = groups
        .iter()
        .map(|(phrase, names)| format!("{} {phrase}", names.join(", ")))
        .collect();
    if entries.len() > named_limit {
        line.push(format!("{} more", entries.len() - named_limit));
    }
    format!("{} runs need a look: {}", entries.len(), line.join(" · "))
}

fn bounded_summary_title(entries: &[ChildResultSummaryPart<'_>], max_title_bytes: usize) -> String {
    let mut limit = entries.len().min(NAMED_CHILDREN);
    while limit > 0 {
        let candidate = summary_line(entries, limit);
        if candidate.len() <= max_title_bytes {
            return candidate;
        }
        limit -= 1;
    }
    truncate_utf8(
        &format!("{} runs need a look", entries.len()),
        max_title_bytes,
    )
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// What one notice says. A notice about one child says what that child's own
/// Message says. A notice about several first names them by what became of
/// each, then gives each one's section, as many as fit.
fn notice_text(entries: &[&ChildResultPendingNoticeV1]) -> String {
    let parts: Vec<_> = entries
        .iter()
        .map(|entry| ChildResultSummaryPart {
            name: &entry.name,
            outcome: entry.outcome,
            markdown: &entry.markdown,
        })
        .collect();
    child_results_summary(&parts, usize::MAX, SECTIONS_BYTES).1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(pending: Option<ChildResultPendingNoticeV1>) -> ChildResultNoticeV1 {
        ChildResultNoticeV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("run-1").unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("conversation-1").unwrap(),
            heard: Some("turn_completed:epoch:1".into()),
            heard_turn: Some("turn_completed:epoch:1".into()),
            pending,
            heard_part: None,
            updated_at_ms: 5,
        }
    }

    fn pending(markdown: &str) -> ChildResultPendingNoticeV1 {
        ChildResultPendingNoticeV1 {
            marker: "input_required:epoch:1:attention-2".into(),
            outcome: ChildOutcomeV1::InputRequired,
            input_id: AgentClientMessageIdV1::new("child-results-1").unwrap(),
            agent_id: Some(AgentIdV1::new("agent-5").unwrap()),
            name: "work-5".into(),
            markdown: markdown.into(),
        }
    }

    #[test]
    fn a_notice_round_trips_and_refuses_empty_or_oversized_text() {
        let record = notice(Some(pending(
            "Your child Run **work-5** is waiting for input.",
        )));
        record.validate().unwrap();
        let wire = serde_json::to_value(&record).unwrap();
        assert_eq!(wire["pending"]["inputId"], "child-results-1");
        assert_eq!(
            serde_json::from_value::<ChildResultNoticeV1>(wire).unwrap(),
            record
        );
        notice(None).validate().unwrap();
        assert!(notice(Some(pending(""))).validate().is_err());
        assert!(
            notice(Some(pending(
                &"x".repeat(MAX_AGENT_TIMELINE_TEXT_BYTES_V1 + 1)
            )))
            .validate()
            .is_err()
        );
        let mut future = notice(None);
        future.schema_version = 2;
        assert!(future.validate().is_err());
    }

    #[test]
    fn a_heard_outcome_is_recorded_and_a_heard_turn_kept_past_later_waits() {
        let mut record = notice(Some(pending("Your child Run **work-5** needs input.")));
        record.hear_pending();
        assert_eq!(
            record.heard.as_deref(),
            Some("input_required:epoch:1:attention-2")
        );
        assert_eq!(record.heard_turn.as_deref(), Some("turn_completed:epoch:1"));
        assert_eq!(record.pending, None);

        let mut turn = pending("Your child Run **work-5** finished a turn.");
        turn.marker = "turn_completed:epoch:2".into();
        turn.outcome = ChildOutcomeV1::TurnCompleted;
        record.pending = Some(turn);
        record.hear_pending();
        assert_eq!(record.heard.as_deref(), Some("turn_completed:epoch:2"));
        assert_eq!(record.heard_turn.as_deref(), Some("turn_completed:epoch:2"));
    }

    #[test]
    fn an_outcome_a_dropped_notice_gave_waits_again_unless_a_newer_one_waits() {
        let mut record = notice(Some(pending("Your child Run **work-5** needs input.")));
        record.hear_pending();
        let steered = AgentClientMessageIdV1::new("child-results-1").unwrap();
        let other = AgentClientMessageIdV1::new("child-results-2").unwrap();
        assert!(!record.unhear(std::slice::from_ref(&other)));
        assert!(record.unhear(std::slice::from_ref(&steered)));
        assert_eq!(
            record
                .pending
                .as_ref()
                .map(|pending| pending.marker.as_str()),
            Some("input_required:epoch:1:attention-2")
        );
        assert_eq!(
            record.pending.as_ref().unwrap().input_id.as_str(),
            "child-results-1-dropped"
        );
        assert_eq!(record.heard, None);
        // A turn heard before it stays heard.
        assert_eq!(record.heard_turn.as_deref(), Some("turn_completed:epoch:1"));
        assert!(!record.unhear(std::slice::from_ref(&steered)));
    }

    /// The turn stopped between the steer and the pass that heard it.
    #[test]
    fn a_part_still_waiting_on_a_dropped_steer_waits_in_no_notice() {
        let mut record = notice(Some(pending("Your child Run **work-5** needs input.")));
        let steered = record.pending.as_ref().unwrap().input_id.clone();
        let other = AgentClientMessageIdV1::new("child-results-2").unwrap();
        assert!(!record.unhear(std::slice::from_ref(&other)));
        assert!(record.unhear(std::slice::from_ref(&steered)));
        let pending = record.pending.as_ref().unwrap();
        assert_eq!(pending.input_id.as_str(), format!("{steered}-dropped"));
        assert_eq!(pending.marker, "input_required:epoch:1:attention-2");
        assert_eq!(record.heard.as_deref(), Some("turn_completed:epoch:1"));
    }

    #[test]
    fn an_outcome_heard_without_a_notice_is_never_unheard_when_a_steer_drops() {
        let mut record = notice(Some(pending("Your child Run **work-5** needs input.")));
        let steered = AgentClientMessageIdV1::new("child-results-1").unwrap();
        record.hear_pending();
        assert!(record.heard_part.is_some());

        record.hear_without_notice(
            "turn_completed:epoch:2".into(),
            ChildOutcomeV1::TurnCompleted,
        );
        assert_eq!(record.heard.as_deref(), Some("turn_completed:epoch:2"));
        assert_eq!(record.heard_turn.as_deref(), Some("turn_completed:epoch:2"));
        assert_eq!(record.pending, None);
        assert_eq!(record.heard_part, None);
        assert!(!record.unhear(std::slice::from_ref(&steered)));
    }

    fn waiting(name: &str, outcome: ChildOutcomeV1) -> ChildResultNoticeV1 {
        ChildResultNoticeV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new(format!("run-{name}")).unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("conversation-1").unwrap(),
            heard: None,
            heard_turn: None,
            pending: Some(ChildResultPendingNoticeV1 {
                marker: format!("marker-{name}"),
                outcome,
                input_id: AgentClientMessageIdV1::new("child-results-1").unwrap(),
                agent_id: Some(AgentIdV1::new(format!("agent-{name}")).unwrap()),
                name: name.into(),
                markdown: format!("Your child Run **{name}** {}.\n", outcome.phrase()),
            }),
            heard_part: None,
            updated_at_ms: 1,
        }
    }

    fn render(parts: &[ChildResultNoticeV1]) -> (AgentNoticeV1, String) {
        child_results_notice(&parts.iter().collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_notice_about_one_child_says_what_its_own_message_says() {
        let (notice, text) = render(&[waiting("work-5", ChildOutcomeV1::TurnCompleted)]);
        assert_eq!(text, "Your child Run **work-5** finished a turn.\n");
        assert_eq!(notice.kind, AgentNoticeKindV1::ChildResults);
        assert_eq!(
            notice.parts,
            [AgentNoticePartV1 {
                agent_id: Some(AgentIdV1::new("agent-work-5").unwrap()),
                name: "work-5".into(),
                outcome: ChildOutcomeV1::TurnCompleted,
            }]
        );
        notice.validate().unwrap();
        let mut heard = waiting("work-5", ChildOutcomeV1::TurnCompleted);
        heard.hear_pending();
        assert!(child_results_notice(&[&heard]).is_none());
    }

    #[test]
    fn a_notice_about_several_children_names_them_by_what_became_of_each_first() {
        let parts = [
            waiting("work-7", ChildOutcomeV1::InputRequired),
            waiting("work-5", ChildOutcomeV1::TurnCompleted),
            waiting("work-6", ChildOutcomeV1::TurnCompleted),
        ];
        let (notice, text) = render(&parts);
        assert_eq!(
            text,
            "3 runs need a look: work-5, work-6 finished a turn · work-7 needs input\n\
             \n---\n\nYour child Run **work-5** finished a turn.\n\
             \n---\n\nYour child Run **work-6** finished a turn.\n\
             \n---\n\nYour child Run **work-7** needs input.\n"
        );
        assert_eq!(
            notice
                .parts
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>(),
            ["work-5", "work-6", "work-7"]
        );
        // The same outcomes have the same revision; another outcome does not.
        let (again, _) = render(&[parts[2].clone(), parts[0].clone(), parts[1].clone()]);
        assert_eq!(again.revision, notice.revision);
        let mut changed = parts.clone();
        changed[0].pending.as_mut().unwrap().marker = "marker-work-7-later".into();
        assert_ne!(render(&changed).0.revision, notice.revision);
    }

    #[test]
    fn a_long_notice_names_every_child_and_leaves_sections_out_past_its_budget() {
        let parts: Vec<_> = (0..40)
            .map(|index| {
                let mut part = waiting(&format!("work-{index:02}"), ChildOutcomeV1::TurnCompleted);
                part.pending.as_mut().unwrap().markdown = format!("{}\n", "x".repeat(4 * 1024));
                part
            })
            .collect();
        let (_, text) = render(&parts);
        let first = text.lines().next().unwrap();
        assert!(first.starts_with("40 runs need a look: work-00, work-01"));
        assert!(first.ends_with("work-31 finished a turn · 8 more"));
        assert!(text.len() <= SECTIONS_BYTES + 512);
        let shown = text.matches(SECTION_BREAK).count() - 1;
        assert!(shown > 10 && shown < 40, "{shown}");
        assert!(text.ends_with(&format!(
            "{} more are left out for length. `dure wait --children any` says where each child stands.\n",
            40 - shown
        )));
    }

    #[test]
    fn child_results_summary_caps_title_and_markdown_within_orchestration_limits() {
        let names: Vec<String> = (0..40)
            .map(|index| format!("worker-with-a-very-long-name-{index:02}"))
            .collect();
        let body = format!("{}\n", "x".repeat(4 * 1024));
        let parts: Vec<_> = names
            .iter()
            .map(|name| ChildResultSummaryPart {
                name,
                outcome: ChildOutcomeV1::Stopped,
                markdown: &body,
            })
            .collect();
        let (title, markdown) = child_results_summary(&parts, 512, SECTIONS_BYTES);
        assert!(title.len() <= 512, "title len {}", title.len());
        assert!(title.starts_with("40 runs need a look: worker-with-a-very-long-name-00"));
        assert!(title.contains(" more"));
        assert!(
            markdown.len() <= SECTIONS_BYTES,
            "markdown len {}",
            markdown.len()
        );
    }
}
