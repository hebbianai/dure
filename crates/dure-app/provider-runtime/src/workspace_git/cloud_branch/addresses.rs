//! Git alone parses trailers. Addresses stay in this read, never in evidence,
//! diagnostics or the arguments of another command.
use super::{HashSet, Path, Repository};
use dure_app::AgentCloudAddressWarningV1;
use dure_source_control::{Budget, GitReader};
use std::time::Duration;

const FORMAT: &str = "--format=%H%x00%ae%x00%ce%x00%(trailers:key=Co-authored-by,key=Signed-off-by,valueonly,unfold)";
const LOG: &[&str] = &[
    "--no-replace-objects",
    "log",
    "--no-show-signature",
    "--no-notes",
    "-z",
    FORMAT,
];

#[derive(PartialEq, Eq, Hash)]
struct Address(String);

impl Address {
    fn personal(value: &str) -> Option<Self> {
        let value = value.trim().to_lowercase();
        let (local, domain) = value.split_once('@')?;
        if domain == "users.noreply.github.com"
            || (local == "noreply"
                && matches!(domain, "github.com" | "anthropic.com" | "openai.com"))
        {
            return None;
        }
        Some(Self(value))
    }
}

pub fn personal_address(value: &str) -> bool {
    Address::personal(value).is_some()
}

fn trailer_address(value: &str) -> &str {
    value
        .rsplit_once('<')
        .and_then(|(_, rest)| rest.split_once('>'))
        .map_or(value, |(address, _)| address)
}

// With -z, Git terminates each group of four fields with NUL even when
// there are no trailers. No subject or message delimiters are involved.
fn records(log: &str) -> impl Iterator<Item = (&str, impl Iterator<Item = Address>)> {
    let mut fields = log.split_terminator('\0');
    std::iter::from_fn(move || {
        let id = fields.next()?;
        if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let identities = [fields.next()?, fields.next()?];
        let trailers = fields.next()?.lines().map(trailer_address);
        Some((
            id,
            identities
                .into_iter()
                .chain(trailers)
                .filter_map(Address::personal),
        ))
    })
}

pub(super) fn check(
    root: &Path,
    branch: &str,
    commit: &str,
    default: Option<&str>,
    repository: Repository,
    reported: &HashSet<String>,
) -> Option<AgentCloudAddressWarningV1> {
    let reader = GitReader::new(root, Budget::new(Duration::from_secs(10), 32 * 1024 * 1024));
    let exclude = format!("--exclude=origin/{branch}");
    let mut args = LOG.to_vec();
    args.extend([commit, "--not"]);
    args.extend(default);
    args.extend([&exclude, "--exclude=origin/HEAD", "--remotes=origin", "--"]);
    let log = reader.read(&args).ok()?;
    let mut known = None;
    let mut count = 0;
    let mut commits = Vec::new();
    for (id, mut addresses) in records(&log) {
        if reported.contains(id) {
            continue;
        }
        let exposed = addresses.any(|address| {
            let history = known.get_or_insert_with(|| history(&reader, default));
            !history.contains(&address)
        });
        if exposed {
            count += 1;
            if commits.len() < 20 {
                commits.push(id.to_owned());
            }
        }
    }
    (count != 0).then_some(AgentCloudAddressWarningV1 {
        repository,
        count,
        commits,
    })
}

/// A missing or timed-out history cannot establish that an address is known.
fn history(reader: &GitReader, default: Option<&str>) -> HashSet<Address> {
    let Some(default) = default else {
        return HashSet::new();
    };
    let mut args = LOG.to_vec();
    args.extend([default, "--"]);
    let log = reader.read(&args).unwrap_or_default();
    records(&log).flat_map(|(_, addresses)| addresses).collect()
}

#[cfg(test)]
#[test]
fn only_the_supported_no_reply_identities_are_exempt() {
    for domain in ["github.com", "anthropic.com", "openai.com"] {
        assert!(Address::personal(&format!("NoReply@{domain}")).is_none());
    }
    assert!(Address::personal("123+Test@Users.NoReply.GitHub.com").is_none());
    assert!(Address::personal("noreply@example.org").is_some());
    assert!(Address::personal("noreply@users.noreply.github.com.example.com").is_some());
}
