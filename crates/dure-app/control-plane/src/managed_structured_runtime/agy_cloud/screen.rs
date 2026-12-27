//! Candidate screen contract, deliberately closed until captured remote
//! frames prove it. Never search the transcript for a status or project.
//! The identity and state must occupy the entire expected header and footer.
use super::{CommandError, protocol_error};

pub(super) fn owner() -> CommandError {
    CommandError::new(
        "cloud_owner_required",
        "Open the remote CLI to review its prompt. Dure did not answer it.",
    )
}

pub(super) fn lost() -> CommandError {
    protocol_error("The remote terminal or its identity could not be verified.")
}

pub(super) fn inspect(text: &str) -> Result<(), CommandError> {
    let lower = text.to_lowercase();
    if [
        "trust",
        "consent",
        "accept terms",
        "sign in",
        "log in",
        "authorize",
        "permission",
        "approval",
        "allow ",
        "continue?",
        "agree to",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return Err(owner());
    }
    if [
        "cli project (",
        "not found",
        "no project",
        "fallback",
        "falling back",
        "default project",
        "creating project",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return Err(lost());
    }
    Ok(())
}

fn lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim_end)
        .filter(|s| !s.is_empty())
        .collect()
}

pub(super) fn ready(
    text: &str,
    project: &str,
    resume: Option<&str>,
) -> Result<Option<String>, CommandError> {
    inspect(text)?;
    match lines(text).as_slice() {
        [] | ["Signing in..."] | ["Connecting..."] => Ok(None),
        [header, thread, ">"] if header.strip_prefix("Remote project: ") == Some(project) => {
            let id = thread
                .strip_prefix("Conversation: ")
                .filter(|id| {
                    dure_provider_adapter::exact_uuid_identity(id)
                        && resume.is_none_or(|expected| expected == *id)
                })
                .ok_or_else(lost)?;
            Ok(Some(id.into()))
        }
        _ => Err(lost()),
    }
}

pub(super) fn resources(text: &str, project: &str, repo: &str) -> Result<String, CommandError> {
    inspect(text)?;
    match lines(text).as_slice() {
        [selected, name, attached, "Esc to close"]
            if selected.strip_prefix("Selected remote project: ") == Some(project)
                && attached.strip_prefix("Repository: ") == Some(repo) =>
        {
            name.strip_prefix("Name: ")
                .filter(|name| {
                    !name.trim().is_empty()
                        && name.len() <= 128
                        && !name.chars().any(char::is_control)
                })
                .map(str::to_owned)
                .ok_or_else(lost)
        }
        _ => Err(lost()),
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Progress {
    Working,
    Completed(String),
    Canceled,
}

pub(super) fn progress(
    text: &str,
    agentview: &str,
    project: &str,
    id: &str,
) -> Result<Option<Progress>, CommandError> {
    let screen = lines(text);
    let [header, thread, content @ .., state] = screen.as_slice() else {
        inspect(text)?;
        return Err(lost());
    };
    if header.strip_prefix("Remote project: ") != Some(project)
        || thread.strip_prefix("Conversation: ") != Some(id)
    {
        inspect(text)?;
        return Err(lost());
    }
    inspect(agentview)?;
    let view = lines(agentview);
    let [project_row, conversation_row, status] = view.as_slice() else {
        return Err(lost());
    };
    if project_row != header || conversation_row != thread {
        return Err(lost());
    }
    if state != status {
        inspect(text)?;
        return Ok(None);
    }
    match (*state, content) {
        ("Working", []) => Ok(Some(Progress::Working)),
        ("Canceled", []) => Ok(Some(Progress::Canceled)),
        ("Completed", ["Assistant", answer @ ..]) if !answer.is_empty() => {
            let body = answer.join("\n");
            if body.trim().is_empty()
                || body.len() > 16384
                || body.chars().any(|c| c.is_control() && c != '\n')
            {
                return Err(lost());
            }
            Ok(Some(Progress::Completed(body)))
        }
        _ => {
            inspect(text)?;
            Err(lost())
        }
    }
}
