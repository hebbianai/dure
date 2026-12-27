//! What a Codex Cloud agent is asked to do with its changes, and what its
//! answer says it did. Its edits stay in the cloud unless it pushes them.

fn line(branch: &str, commit: &str) -> String {
    format!("Branch `{branch}` at `{commit}`")
}

pub(super) fn request(branch: &str) -> String {
    format!(
        "Whenever you change files of a Git repository in this conversation, and unless the user says not to publish them: commit them, push the commit to the branch {branch} on origin, and end your answer with this line, with the full commit ID that you pushed:\n{}",
        line(branch, "COMMIT")
    )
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
    assert_eq!(named_commit(&request(branch), branch), None);
    assert_eq!(named_commit("Nothing to change.", branch), None);
}
