//! What the person decided for a project (#2846): the answer they gave on
//! a question's card, kept with "Do it this way from now on", so that no
//! agent of the project asks it again. Only the person keeps or removes
//! one; every agent of the project reads them before it asks.
//!
//! A decision is the person's word for a project, never a permission: a
//! question marked as one is never kept ([`Question::permission`]).
//!
//! [`Question::permission`]: crate::ask::Question::permission

use serde::{Deserialize, Serialize};

use crate::ask::one_line;
use crate::conversation::check_line;
use crate::id::{PrincipalId, ResourceId};

/// The most decisions one project keeps. An agent reads all of them before
/// it asks, so they stay one page; a 21st pushes out the oldest.
pub const MAX_DECISIONS: usize = 20;

/// The most bytes of a project's name: a folder's path.
const MAX_PROJECT_BYTES: usize = 4096;

/// One answer the person kept for a project, with the words it answered:
/// they are copied, so a decision outlives its message and its agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    /// Never given twice in the workspace, and higher for each newer
    /// decision: an agent names the list it read by the highest it saw.
    pub number: u64,
    /// What it holds for: the Git directory every worktree of the
    /// question's repository shares, or the folder outside Git, as the
    /// agent's backend named it ([`Question::project`]).
    ///
    /// [`Question::project`]: crate::ask::Question::project
    pub project: String,
    /// The beginning of what was asked, on one line ([`crate::ask::quoted`]).
    pub question: String,
    /// What the person answered on its card, whole, on one line.
    pub answer: String,
    /// The agent that asked.
    pub asked_by: PrincipalId,
    /// When the person answered.
    pub decided_at_ms: i64,
    /// The question's message.
    pub conversation: ResourceId,
    pub seq: u64,
}

/// Why `project` names no folder.
pub fn check_project(project: &str) -> Result<(), &'static str> {
    check_line(project, MAX_PROJECT_BYTES).map_err(|_| "project")
}

/// The words of an answer on one line, each of its lines apart: the labels
/// chosen, or each field with its value. Whole, never cut as a preview is:
/// agents act on it instead of asking, and a card's own limits bound it.
/// None when nothing of it shows.
pub(crate) fn answer_line(words: &str) -> Option<String> {
    let lines: Vec<&str> = words
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    one_line(&lines.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_keeps_its_lines_apart_on_one_line() {
        assert_eq!(
            answer_line("Day: Monday\nTime: 10:00").as_deref(),
            Some("Day: Monday; Time: 10:00")
        );
        assert_eq!(answer_line(" \n "), None);
    }

    #[test]
    fn a_long_answer_is_kept_whole() {
        let notes = "n".repeat(900);
        let kept = answer_line(&format!("Notes: {notes}\nScope: staging only"));
        let kept = kept.expect("an answer");
        assert!(kept.ends_with("; Scope: staging only"), "{kept}");
        assert!(kept.len() > crate::ask::MAX_QUOTED);
    }

    #[test]
    fn a_project_is_one_line() {
        assert_eq!(check_project("/work/dure/.git"), Ok(()));
        assert_eq!(check_project("/work/dure\n/.git"), Err("project"));
        assert_eq!(check_project(""), Err("project"));
    }
}
