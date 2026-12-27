//! What a Codex Cloud agent is asked to do with its changes, and what its
//! answer says it did. Its edits stay in the cloud unless it pushes them.

use super::cloud::repository::Repository;
use dure_app::AgentCloudRepositoryV1;

fn line(branch: &str, commit: &str) -> String {
    format!("Branch `{branch}` at `{commit}`")
}

/// What Dure adds to the first message. A push to a repository that others see
/// publishes the work and can't be taken back, so only a private one is asked
/// for by default, and one that the person allowed.
pub(super) fn request(branch: &str, repository: &Repository, allowed: bool) -> String {
    let named = line(branch, "COMMIT");
    let place = match &repository.name {
        Some(name) => format!("of {name}"),
        None => "on origin".into(),
    };
    if allowed || repository.seen_by == AgentCloudRepositoryV1::Private {
        return format!(
            "Whenever you change files of the repository in this conversation, and unless the user says not to publish them: commit them and push the commit to the branch {branch} {place}. Push to no other branch, never force a push, and open a pull request only if the user asks for one. Then end your answer with this line, with the full commit ID that you pushed:\n{named}"
        );
    }
    format!(
        "Only publish what the user asks for. If the user asks you to push your changes, use the branch {branch} {place}, and never force a push. After a push, end your answer with this line, with the full commit ID that you pushed:\n{named}\nWhenever you changed files and didn't push them, end your answer with this line instead:\n{UNPUSHED}"
    )
}

const UNPUSHED: &str = "Changes not pushed.";

/// Whether `answer` ends by saying that its changes are only in the cloud.
pub(super) fn says_unpushed(answer: &str) -> bool {
    let last = answer.lines().rfind(|line| !line.trim().is_empty());
    last.is_some_and(|line| line.trim().trim_matches(['*', '`', '_', '-', ' ']) == UNPUSHED)
}

/// The commit that `answer` says is on `branch`.
pub(super) fn named_commit<'a>(answer: &'a str, branch: &str) -> Option<&'a str> {
    let named = line(branch, "");
    let before = named.strip_suffix('`')?;
    let rest = answer
        .lines()
        .rev()
        .find_map(|line| line.split_once(before))?;
    let (commit, _) = rest.1.split_once('`')?;
    (matches!(commit.len(), 40 | 64)
        && commit
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')))
    .then_some(commit)
}

#[cfg(test)]
#[test]
fn an_answer_names_one_full_commit_on_its_own_branch() {
    let (branch, commit) = ("codex/dure-1", "0123456789".repeat(4));
    let said = line(branch, &commit);
    assert_eq!(
        named_commit(&format!("Done.\n\n- {said}.\n"), branch),
        Some(&*commit)
    );
    assert_eq!(named_commit(&said, "codex/dure-2"), None);
    assert_eq!(named_commit(&line(branch, "0123456"), branch), None);
    assert_eq!(
        named_commit(
            &request(
                branch,
                &Repository {
                    name: None,
                    seen_by: AgentCloudRepositoryV1::Unknown
                },
                false
            ),
            branch
        ),
        None
    );
    assert_eq!(named_commit("Nothing to change.", branch), None);
    assert!(says_unpushed("Fixed it.\n\n**Changes not pushed.**\n"));
    assert!(!says_unpushed("Changes not pushed.\n\nThen I pushed them."));
    assert!(!says_unpushed("Nothing to change."));
}
