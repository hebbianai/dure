//! What the desktop app signs when the person answers, on its card, for a full
//! Host (#3460): whether a phone of its own hub may answer for them, and whether
//! a provider there may trust a folder. The app signs these bytes and the Host's
//! backend checks them, so both have them from here. Each kind of answer begins
//! with a tag of its own, so one is never taken for another.

use serde::{Deserialize, Serialize};

/// Where the Host keeps the key of the app whose answers count, in its Dure home.
pub const KEY_FILE: &str = "hub-answers-key.json";

/// What [`KEY_FILE`] says: the public key, as lowercase hexadecimal.
#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct KeyFile {
    pub key: String,
}

/// `server_id` is the Host's hub, so no other Host takes the answer, and
/// `at_ms` puts it after the one before.
#[must_use]
pub fn signed_bytes(server_id: &str, device_id: &str, allow: bool, at_ms: u64) -> Vec<u8> {
    let mut bytes = tagged(b"dure-phone-answers:1\0", &[server_id, device_id]);
    bytes.push(u8::from(allow));
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

/// Each text after its length, so that none runs into the next.
fn tagged(tag: &[u8], texts: &[&str]) -> Vec<u8> {
    let mut bytes = tag.to_vec();
    for text in texts {
        bytes.extend((text.len() as u64).to_be_bytes());
        bytes.extend(text.as_bytes());
    }
    bytes
}

/// What a provider trusts: a folder, in one of the person's accounts there.
#[derive(Clone, Copy, Debug)]
pub struct TrustedFolder<'a> {
    pub folder: &'a str,
    pub provider: &'a str,
    /// The account's folder in the Dure home; none is the person's own login.
    pub account: Option<&'a str>,
}

impl TrustedFolder<'_> {
    fn signed(&self, tag: &[u8], server: &str, about: &str) -> Vec<u8> {
        let account = self.account.unwrap_or_default();
        let mut bytes = tagged(tag, &[server, about, self.folder, self.provider, account]);
        bytes.push(u8::from(self.account.is_some()));
        bytes
    }
}

/// The person trusts `folder` for the start `operation_id`, which waits for it
/// on `server`, the scope of the Host's backend.
#[must_use]
pub fn folder_trust_bytes(
    server: &str,
    operation_id: &str,
    folder: &TrustedFolder<'_>,
    at_ms: u64,
) -> Vec<u8> {
    let mut bytes = folder.signed(b"dure-folder-trust:1\0", server, operation_id);
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

/// The person trusts `folders` as projects on `server`, for every provider that
/// has a record there. Their number comes first, so that none reads as another
/// part.
#[must_use]
pub fn project_trust_bytes(server: &str, folders: &[String], at_ms: u64) -> Vec<u8> {
    let mut bytes = tagged(b"dure-project-trust:1\0", &[server]);
    bytes.extend((folders.len() as u64).to_be_bytes());
    let folders: Vec<&str> = folders.iter().map(String::as_str).collect();
    bytes.extend(tagged(b"", &folders));
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

/// The person takes back the trust they gave at `given_at_ms`.
#[must_use]
pub fn folder_take_back_bytes(
    server: &str,
    folder: &TrustedFolder<'_>,
    given_at_ms: u64,
    at_ms: u64,
) -> Vec<u8> {
    let mut bytes = folder.signed(b"dure-folder-take-back:1\0", server, "");
    bytes.extend(given_at_ms.to_be_bytes());
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

/// One account entry in a signed remote project account set request.
#[derive(Clone, Copy, Debug)]
pub struct SignedProjectAccount<'a> {
    pub provider_id: &'a str,
    pub account_id: &'a str,
    pub provider_identity: Option<&'a str>,
}

/// Empty projects revoke a keep. Length prefixes bind every field, including
/// identities containing a separator, to this operation and server.
#[must_use]
pub fn account_keep_bytes(
    server: &str,
    account: SignedProjectAccount<'_>,
    projects: &[&str],
    at_ms: u64,
) -> Vec<u8> {
    let mut bytes = tagged(
        b"dure-account-keep:1\0",
        &[
            server,
            account.provider_id,
            account.account_id,
            account.provider_identity.unwrap_or_default(),
        ],
    );
    bytes.push(u8::from(account.provider_identity.is_some()));
    bytes.extend((projects.len() as u64).to_be_bytes());
    bytes.extend(tagged(b"", projects));
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

/// The person sets the allowed accounts for `project_id` on `server` (#4643,
/// #3734). An empty slice means NO account is allowed for that project.
#[must_use]
pub fn project_accounts_set_bytes(
    server: &str,
    project_id: &str,
    accounts: &[SignedProjectAccount<'_>],
    at_ms: u64,
) -> Vec<u8> {
    let mut bytes = tagged(b"dure-project-accounts-set:1\0", &[server, project_id]);
    bytes.extend((accounts.len() as u64).to_be_bytes());
    for account in accounts {
        let identity = account.provider_identity.unwrap_or_default();
        bytes.extend(tagged(
            b"",
            &[account.provider_id, account.account_id, identity],
        ));
        bytes.push(u8::from(account.provider_identity.is_some()));
    }
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

/// The person removes the allowed account restriction for `project_id` on
/// `server`, returning it to unrestricted.
#[must_use]
pub fn project_accounts_clear_bytes(server: &str, project_id: &str, at_ms: u64) -> Vec<u8> {
    let mut bytes = tagged(b"dure-project-accounts-clear:1\0", &[server, project_id]);
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

/// Exact destination bound to a person-confirmed manual move outside a
/// project's allowed account set.
#[derive(Clone, Copy, Debug)]
pub enum SignedManualMoveTarget<'a> {
    /// Account switch or cross-provider move to `account_id` (`"default"` or
    /// registered `reference_id`) on `provider_id`.
    Account {
        provider_id: &'a str,
        account_id: &'a str,
    },
    /// Project move of an agent to `project_id`.
    Project { project_id: &'a str },
}

/// The person confirmed moving `agent_id` to `target` outside a project's
/// allowed account set on `server` (#4643, #3734).
#[must_use]
pub fn project_accounts_manual_move_bytes(
    server: &str,
    agent_id: &str,
    target: SignedManualMoveTarget<'_>,
    at_ms: u64,
) -> Vec<u8> {
    let mut bytes = tagged(
        b"dure-project-accounts-manual-move:1\0",
        &[server, agent_id],
    );
    match target {
        SignedManualMoveTarget::Account {
            provider_id,
            account_id,
        } => {
            bytes.push(1);
            bytes.extend(tagged(b"", &[provider_id, account_id]));
        }
        SignedManualMoveTarget::Project { project_id } => {
            bytes.push(2);
            bytes.extend(tagged(b"", &[project_id]));
        }
    }
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_part_changes_what_is_signed() {
        let signed = signed_bytes("host", "phone", true, 7);
        for other in [
            signed_bytes("hostp", "hone", true, 7),
            signed_bytes("other", "phone", true, 7),
            signed_bytes("host", "other", true, 7),
            signed_bytes("host", "phone", false, 7),
            signed_bytes("host", "phone", true, 8),
        ] {
            assert_ne!(signed, other);
        }
    }

    #[test]
    fn each_part_of_a_folder_answer_changes_what_is_signed() {
        let folder = TrustedFolder {
            folder: "/work/a",
            provider: "claude",
            account: None,
        };
        let given = [
            folder_trust_bytes("host", "start", &folder, 7),
            folder_trust_bytes("hosts", "tart", &folder, 7),
            folder_trust_bytes("host", "other", &folder, 7),
            folder_trust_bytes("host", "start", &folder, 8),
            folder_take_back_bytes("host", &folder, 7, 8),
            folder_take_back_bytes("host", &folder, 8, 7),
            signed_bytes("host", "start", true, 7),
        ];
        let others = [
            TrustedFolder {
                folder: "/work/b",
                ..folder
            },
            TrustedFolder {
                provider: "codex",
                ..folder
            },
            TrustedFolder {
                account: Some("claude-work"),
                ..folder
            },
            TrustedFolder {
                account: Some(""),
                ..folder
            },
        ]
        .map(|other| folder_trust_bytes("host", "start", &other, 7));
        let projects = [
            project_trust_bytes("host", &["/work/a".into()], 7),
            project_trust_bytes("hosts", &["/work/a".into()], 7),
            project_trust_bytes("host", &["/work/b".into()], 7),
            project_trust_bytes("host", &["/work/a".into(), "/work/b".into()], 7),
            project_trust_bytes("host", &["/work/a/work/b".into()], 7),
            project_trust_bytes("host", &["/work/a".into()], 8),
        ];
        let all = || given.iter().chain(&others).chain(&projects);
        let signed: std::collections::BTreeSet<_> = all().collect();
        assert_eq!(signed.len(), all().count());
    }

    #[test]
    fn each_part_of_a_project_accounts_answer_changes_what_is_signed() {
        let a = SignedProjectAccount {
            provider_id: "claude",
            account_id: "work-1",
            provider_identity: Some("u1\0org1"),
        };
        let b = SignedProjectAccount {
            provider_id: "claude",
            account_id: "work-1",
            provider_identity: None,
        };
        let c = SignedProjectAccount {
            provider_id: "claude",
            account_id: "work-1",
            provider_identity: Some(""),
        };
        let d = SignedProjectAccount {
            provider_id: "codex",
            account_id: "work-1",
            provider_identity: Some("u1\0org1"),
        };
        let e = SignedProjectAccount {
            provider_id: "claude",
            account_id: "work-2",
            provider_identity: Some("u1\0org1"),
        };
        let cases = [
            account_keep_bytes("host", a, &["proj-a"], 7),
            account_keep_bytes("host", a, &[], 7),
            account_keep_bytes("host", a, &["proj-b"], 7),
            account_keep_bytes("host", b, &["proj-a"], 7),
            account_keep_bytes("host", c, &["proj-a"], 7),
            account_keep_bytes("host", d, &["proj-a"], 7),
            account_keep_bytes("host", a, &["proj-a"], 8),
            account_keep_bytes("hosts", a, &["proj-a"], 7),
            project_accounts_set_bytes("host", "proj-a", &[], 7),
            project_accounts_set_bytes("host", "proj-a", &[a], 7),
            project_accounts_set_bytes("hosts", "proj-a", &[a], 7),
            project_accounts_set_bytes("host", "proj-b", &[a], 7),
            project_accounts_set_bytes("host", "proj-a", &[a], 8),
            project_accounts_set_bytes("host", "proj-a", &[b], 7),
            project_accounts_set_bytes("host", "proj-a", &[c], 7),
            project_accounts_set_bytes("host", "proj-a", &[d], 7),
            project_accounts_set_bytes("host", "proj-a", &[e], 7),
            project_accounts_set_bytes("host", "proj-a", &[a, e], 7),
            project_accounts_clear_bytes("host", "proj-a", 7),
            project_accounts_clear_bytes("hosts", "proj-a", 7),
            project_accounts_clear_bytes("host", "proj-b", 7),
            project_accounts_clear_bytes("host", "proj-a", 8),
            project_accounts_manual_move_bytes(
                "host",
                "agent-1",
                SignedManualMoveTarget::Account {
                    provider_id: "claude",
                    account_id: "work-1",
                },
                7,
            ),
            project_accounts_manual_move_bytes(
                "hosts",
                "agent-1",
                SignedManualMoveTarget::Account {
                    provider_id: "claude",
                    account_id: "work-1",
                },
                7,
            ),
            project_accounts_manual_move_bytes(
                "host",
                "agent-2",
                SignedManualMoveTarget::Account {
                    provider_id: "claude",
                    account_id: "work-1",
                },
                7,
            ),
            project_accounts_manual_move_bytes(
                "host",
                "agent-1",
                SignedManualMoveTarget::Account {
                    provider_id: "codex",
                    account_id: "work-1",
                },
                7,
            ),
            project_accounts_manual_move_bytes(
                "host",
                "agent-1",
                SignedManualMoveTarget::Account {
                    provider_id: "claude",
                    account_id: "default",
                },
                7,
            ),
            project_accounts_manual_move_bytes(
                "host",
                "agent-1",
                SignedManualMoveTarget::Account {
                    provider_id: "claude",
                    account_id: "work-1",
                },
                8,
            ),
            project_accounts_manual_move_bytes(
                "host",
                "agent-1",
                SignedManualMoveTarget::Project {
                    project_id: "proj-b",
                },
                7,
            ),
            project_accounts_manual_move_bytes(
                "host",
                "agent-1",
                SignedManualMoveTarget::Project {
                    project_id: "proj-c",
                },
                7,
            ),
            project_accounts_manual_move_bytes(
                "host",
                "agent-1",
                SignedManualMoveTarget::Project {
                    project_id: "proj-b",
                },
                8,
            ),
        ];
        let unique: std::collections::BTreeSet<_> = cases.iter().collect();
        assert_eq!(unique.len(), cases.len());
    }
}
