//! What Dure asks a cloud agent to do with its changes, the same for every
//! provider. What each has to say after a push is its own.
use super::repository::Repository;
use dure_app::{AgentCloudPushRequestV1, AgentCloudRepositoryV1::Private};

pub(crate) struct PushRequest {
    /// The repository's changes are to be pushed unless the user says not to.
    pub(crate) by_default: bool,
    pub(crate) text: String,
    /// What the conversation says that Dure added.
    pub(crate) added: AgentCloudPushRequestV1,
}

/// A push to a repository that others see publishes the work and can't be
/// taken back, so only a private one is asked for by default, and one that the
/// person `allowed`.
pub(crate) fn push_request(branch: &str, repository: &Repository, allowed: bool) -> PushRequest {
    let by_default = allowed || repository.seen_by == Private;
    let place = match &repository.name {
        Some(name) => format!("of {name}"),
        None => "on origin".into(),
    };
    let text = if by_default {
        format!(
            "Whenever you change files of the repository in this conversation, and unless the user says not to publish them: commit them and push the commit to the branch {branch} {place}. Push to no other branch, never force a push, and open a pull request only if the user asks for one."
        )
    } else {
        format!(
            "Only publish what the user asks for. If the user asks you to push your changes, use the branch {branch} {place}, and never force a push."
        )
    };
    PushRequest {
        by_default,
        text,
        added: AgentCloudPushRequestV1 {
            branch: branch.to_owned(),
            repository: repository.seen_by,
            allowed,
        },
    }
}
