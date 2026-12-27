use super::{
    AgentSpawnContractErrorV1, AgentSpawnExistingWorkspaceAuthorityV1, MAX_BRANCH_BYTES,
    invalid_plan,
};
use crate::GitCheckoutInstanceV1;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSpawnBranchModeV1 {
    #[default]
    Create,
    Existing,
}

impl AgentSpawnBranchModeV1 {
    fn is_create(&self) -> bool {
        *self == Self::Create
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentSpawnWorktreePolicyV1 {
    ProjectRoot,
    /// The local project identifies the repository. The provider owns the checkout.
    Cloud {
        #[serde(
            rename = "environmentId",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        environment_id: Option<String>,
    },
    Dedicated {
        base_commit_sha: String,
        branch: String,
        #[serde(default, skip_serializing_if = "AgentSpawnBranchModeV1::is_create")]
        branch_mode: AgentSpawnBranchModeV1,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkout_path: Option<String>,
    },
    ExistingWorkspace {
        source: Box<AgentSpawnExistingWorkspaceAuthorityV1>,
    },
    ExistingCheckout {
        instance: GitCheckoutInstanceV1,
        branch: String,
        base_commit_sha: String,
    },
}

pub(super) fn validate_worktree(
    worktree: &AgentSpawnWorktreePolicyV1,
) -> Result<(), AgentSpawnContractErrorV1> {
    if let AgentSpawnWorktreePolicyV1::Cloud {
        environment_id: Some(id),
    } = worktree
        && (id.is_empty()
            || id.len() > 256
            || !id.as_bytes()[0].is_ascii_alphanumeric()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~')))
    {
        return Err(invalid_plan(
            "environmentId",
            "must be a bounded cloud environment ID",
        ));
    }
    if let AgentSpawnWorktreePolicyV1::Dedicated {
        base_commit_sha,
        branch,
        checkout_path,
        ..
    } = worktree
    {
        validate_base_commit(base_commit_sha)?;
        if let Some(path) = checkout_path {
            if !std::path::Path::new(path).is_absolute()
                || path.len() > 4096
                || path.chars().any(char::is_control)
            {
                return Err(invalid_plan(
                    "checkoutPath",
                    "must be a bounded absolute path",
                ));
            }
        }
        if !valid_branch(branch) {
            return Err(invalid_plan("branch", "is not a safe bounded Git ref name"));
        }
    }
    if let AgentSpawnWorktreePolicyV1::ExistingWorkspace { source } = worktree {
        source.validate()?;
    }
    if let AgentSpawnWorktreePolicyV1::ExistingCheckout {
        base_commit_sha, ..
    } = worktree
    {
        validate_base_commit(base_commit_sha)?;
    }
    Ok(())
}

fn validate_base_commit(base_commit_sha: &str) -> Result<(), AgentSpawnContractErrorV1> {
    if !matches!(base_commit_sha.len(), 40 | 64)
        || !base_commit_sha
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid_plan(
            "baseCommitSha",
            "must be a full lowercase SHA-1 or SHA-256 object id",
        ));
    }
    Ok(())
}

pub(super) fn hash_worktree(hash: &mut Sha256, worktree: &AgentSpawnWorktreePolicyV1) {
    use super::hash_field;
    match worktree {
        AgentSpawnWorktreePolicyV1::Cloud { environment_id } => {
            hash_field(hash, "worktree", "cloud");
            if let Some(id) = environment_id {
                hash_field(hash, "environment_id", id);
            }
        }
        AgentSpawnWorktreePolicyV1::ProjectRoot => {
            hash_field(hash, "worktree", "project_root");
        }
        AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha,
            branch,
            branch_mode,
            checkout_path,
        } => {
            hash_field(hash, "worktree", "dedicated");
            hash_field(hash, "base_commit", base_commit_sha);
            hash_field(hash, "branch", branch);
            if *branch_mode == AgentSpawnBranchModeV1::Existing {
                hash_field(hash, "branch_mode", "existing");
            }
            if let Some(path) = checkout_path {
                hash_field(hash, "checkout_path", path);
            }
        }
        AgentSpawnWorktreePolicyV1::ExistingWorkspace { source } => {
            hash_field(hash, "worktree", "existing_workspace");
            let source = serde_json::to_string(source)
                .expect("spawn source authority has an infallible wire representation");
            hash_field(hash, "source_authority", &source);
        }
        AgentSpawnWorktreePolicyV1::ExistingCheckout {
            instance,
            branch,
            base_commit_sha,
        } => {
            hash_field(hash, "worktree", "existing_checkout");
            let instance = serde_json::to_string(instance)
                .expect("checkout instance has an infallible wire representation");
            hash_field(hash, "checkout_instance", &instance);
            hash_field(hash, "branch", branch);
            hash_field(hash, "base_commit", base_commit_sha);
        }
    }
}

/// Whether a plan may carry `branch`: a conservative subset of Git's ref-name
/// rules, bounded to 256 bytes. `validBranch` in
/// `cli/lib/contracts/agent-spawn-worktree.mjs` is the CLI and frontend copy;
/// both are held to `testdata/worktree-names-v1.json`.
fn valid_branch(branch: &str) -> bool {
    !(branch.is_empty()
        || branch.len() > MAX_BRANCH_BYTES
        || branch.starts_with(['-', '/'])
        || branch.ends_with(['.', '/'])
        || branch.ends_with(".lock")
        || branch == "@"
        || branch.contains("..")
        || branch.contains("@{")
        || branch.contains("//")
        || branch.split('/').any(|component| {
            component.is_empty() || component.starts_with('.') || component.ends_with(".lock")
        })
        || branch.bytes().any(|byte| {
            byte.is_ascii_control()
                || matches!(byte, b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        }))
}

/// Replaces each character outside Unicode Alphabetic and Number, `-` and `_`
/// with one `-`.
fn sanitize_worktree_segment(segment: &str) -> String {
    segment
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect()
}

/// The worktree directory for a branch: its last `/` segment, sanitized, after
/// surrounding Unicode `White_Space` and trailing `/` are dropped.
/// `worktreeDirectoryName` in `cli/lib/contracts/agent-spawn-worktree.mjs` is
/// the CLI and frontend copy; both are held to `testdata/worktree-names-v1.json`.
pub fn worktree_directory_name(branch: &str) -> String {
    let trimmed = branch.trim().trim_end_matches('/');
    sanitize_worktree_segment(trimmed.rsplit('/').next().unwrap_or(trimmed))
}

#[cfg(test)]
mod tests {
    use super::{valid_branch, worktree_directory_name};
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct NamingVectors {
        schema_version: u32,
        cases: Vec<NamingCase>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct NamingCase {
        case: String,
        branch: String,
        valid_branch: bool,
        directory_name: String,
    }

    #[test]
    fn branch_and_directory_names_follow_the_shared_vectors() {
        let vectors: NamingVectors =
            serde_json::from_str(include_str!("../../testdata/worktree-names-v1.json")).unwrap();
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            assert_eq!(
                valid_branch(&case.branch),
                case.valid_branch,
                "{}",
                case.case
            );
            assert_eq!(
                worktree_directory_name(&case.branch),
                case.directory_name,
                "{}",
                case.case
            );
        }
    }
}
