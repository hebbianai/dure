//! Git alone parses trailers. Addresses stay in this read, never in evidence,
//! diagnostics or the arguments of another command.
use crate::Budget;
use std::collections::HashSet;
use std::time::Duration;

pub fn budget() -> Budget {
    Budget::new(Duration::from_secs(10), 32 * 1024 * 1024)
}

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

/// Whether `value` can belong to a person: no address that GitHub or a
/// provider gives out so that nobody is written to. A task for a cloud agent
/// is read by the same rule as a commit.
pub fn is_personal(value: &str) -> bool {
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

/// Return only full commit IDs. Both reads stay with the caller's transport
/// and share its deadline. Missing history cannot establish prior exposure.
pub fn exposed(
    mut read: impl FnMut(&[&str]) -> Option<String>,
    revisions: &[&str],
    history: &[&str],
    reported: &HashSet<String>,
) -> Option<Vec<String>> {
    let mut args = LOG.to_vec();
    args.extend_from_slice(revisions);
    args.push("--");
    let log = read(&args)?;
    let mut known = None;
    let mut commits = Vec::new();
    for (id, mut addresses) in records(&log) {
        if reported.contains(id) {
            continue;
        }
        if addresses.any(|address| {
            let known = known.get_or_insert_with(|| {
                if history.is_empty() {
                    return HashSet::new();
                }
                let mut args = LOG.to_vec();
                args.extend_from_slice(history);
                args.push("--");
                let log = read(&args).unwrap_or_default();
                records(&log).flat_map(|(_, addresses)| addresses).collect()
            });
            !known.contains(&address)
        }) {
            commits.push(id.to_owned());
        }
    }
    Some(commits)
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
