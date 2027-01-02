use super::{HashSet, Path, Repository};
use dure_app::AgentCloudAddressWarningV1;
use dure_source_control::{GitReader, addresses};

pub(super) fn check(
    root: &Path,
    branch: &str,
    commit: &str,
    default: Option<&str>,
    repository: Repository,
    reported: &HashSet<String>,
) -> Option<AgentCloudAddressWarningV1> {
    let reader = GitReader::new(root, addresses::budget());
    let exclude = format!("--exclude=origin/{branch}");
    let mut revisions = vec![commit, "--not"];
    revisions.extend(default);
    revisions.extend([&exclude, "--exclude=origin/HEAD", "--remotes=origin"]);
    let mut commits = addresses::exposed(
        |args| reader.read(args).ok(),
        &revisions,
        default.as_slice(),
        reported,
    )?;
    let count = commits.len();
    commits.truncate(20);
    (count != 0).then_some(AgentCloudAddressWarningV1 {
        repository,
        count,
        commits,
    })
}
