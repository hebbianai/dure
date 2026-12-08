//! Taking a paired computer off this phone.
//!
//! There are two ways. A person forgets the computer here: only its entry goes
//! ([`unpair_hub`]), because the servers it granted keep working without it.
//! Or the computer removed this phone and answers with a refusal: what it
//! granted goes too ([`take_back_grant`]).

use crate::{hub_store, identity_store, push_key, server_store, CommandError};
use std::path::{Path, PathBuf};

/// Where this phone keeps what a pairing gives it.
pub(crate) struct PairingStores {
    /// The server list ([`server_store`]).
    pub servers: PathBuf,
    /// The SSH keys, per server and the pairing key ([`identity_store`]).
    pub keys: PathBuf,
    /// The paired computers ([`hub_store`]).
    pub hubs: PathBuf,
    /// The push key folder ([`push_key`]).
    pub push: PathBuf,
}

/// Drops what computer `hub_id` gave this phone, because that computer removed
/// the phone. Called under the device reset guard.
///
/// - The servers it granted go, with their keys: it has taken the phone's key
///   off them, and the phone cannot put it back. Another computer's servers and
///   typed-in ones stay.
/// - A paired server with no computer on record ([`ServerEntry::granted_by`])
///   may be any computer's, so it stays while another computer is paired and
///   goes with the last one. A dead row can be deleted by hand; a working one
///   comes back only at the desk of the computer that granted it.
/// - The pairing key goes once nothing paired is left. Until then another
///   computer files this phone under it ([`identity_store::pairing_identity`]),
///   and a new key would leave the old one on that computer's servers when it
///   removes this phone. The computer that refused keeps no record of the key,
///   so pairing with it again under the same key starts a new one.
///
/// The computer's own entry goes last. It is what asks the computer again, so a
/// cleanup that failed part-way is finished by the next refusal.
///
/// [`ServerEntry::granted_by`]: server_store::ServerEntry::granted_by
pub(crate) fn take_back_grant(stores: &PairingStores, hub_id: &str) -> Result<(), CommandError> {
    let hubs = hub_store::load(&stores.hubs)?.hubs;
    let last_computer = hubs.iter().all(|hub| hub.id == hub_id);

    let mut document = server_store::load(&stores.servers)?;
    let taken = server_store::drop_paired(&mut document, |granted_by| {
        granted_by.map_or(last_computer, |computer| computer == hub_id)
    });
    for id in &taken {
        identity_store::forget(&stores.keys, id)?;
    }
    server_store::save(&stores.servers, &document)?;

    if last_computer && !document.servers.iter().any(|server| server.paired) {
        identity_store::forget_pairing_identity(&stores.keys)?;
    }
    unpair_hub(&stores.hubs, &stores.push, hub_id)?;
    Ok(())
}

/// Takes computer `id` out of the paired store in `hubs`. `true` when it was
/// there.
///
/// The push epoch in `push_root` rises first ([`push_key::supersede`]): a
/// computer no longer paired keeps no grant to send this phone alerts, and
/// an epoch that cannot rise keeps the computer listed rather than claim it
/// was cut off. Every removal of a paired computer goes through here. Called
/// under the device reset guard.
pub(crate) fn unpair_hub(hubs: &Path, push_root: &Path, id: &str) -> Result<bool, CommandError> {
    let mut document = hub_store::load(hubs)?;
    if !document.hubs.iter().any(|entry| entry.id == id) {
        return Ok(false);
    }
    push_key::supersede(push_root).map_err(|message| CommandError {
        code: "push_epoch_failed".to_string(),
        message,
    })?;
    hub_store::remove(&mut document, id);
    hub_store::save(hubs, &document)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use identity_store::KeyRole;

    fn paired(id: &str, label: &str) -> hub_store::HubEntry {
        hub_store::HubEntry {
            id: id.to_string(),
            box_label: label.to_string(),
            endpoint: "192.168.0.12:47823".to_string(),
            fingerprint: id.to_string(),
            token: "token-1".to_string(),
            relay_endpoint: Some("relay.example:8787".to_string()),
            server_id: Some("server-1".to_string()),
            push_registration: Some(dure_hub_protocol::push::PUSH_REGISTRATION_VERSION),
        }
    }

    /// #660: a forgotten computer keeps no grant. The push epoch rises
    /// before its entry leaves the store, and an epoch that cannot rise
    /// keeps the computer listed.
    #[test]
    fn unpairing_a_computer_raises_the_push_epoch_before_its_entry_goes() {
        use dure_hub_protocol::push::PushPreference;
        let root = tempfile::tempdir().unwrap();
        let hubs = root.path().join("config").join(hub_store::HUB_STORE_FILE);
        let push = root.path().join("push");
        let [early, laptop, desktop] = [b"early".as_slice(), b"laptop", b"desktop"]
            .map(dure_hub_protocol::fingerprint::of_der);
        let mut document = hub_store::HubDocument::default();
        for (id, label) in [
            (&early, "Early"),
            (&laptop, "Laptop"),
            (&desktop, "Desktop"),
        ] {
            hub_store::upsert(&mut document, paired(id, label)).unwrap();
        }
        hub_store::save(&hubs, &document).unwrap();
        let epoch = || push_key::PushKey::load_or_create(&push).unwrap().epoch();

        // Before any alert was granted there is no epoch to raise.
        assert!(!unpair_hub(&hubs, &push, "SHA256:unknown").unwrap());
        assert!(unpair_hub(&hubs, &push, &early).unwrap());
        assert!(!push.exists());

        let mut key = push_key::PushKey::load_or_create(&push).unwrap();
        key.prepare_grants(&push, PushPreference::All).unwrap();
        assert_eq!(epoch(), 1);
        assert!(unpair_hub(&hubs, &push, &laptop).unwrap());
        assert_eq!(epoch(), 2);
        let left: Vec<_> = hub_store::load(&hubs)
            .unwrap()
            .hubs
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(left, std::slice::from_ref(&desktop));
        // A computer no longer listed raises nothing.
        assert!(!unpair_hub(&hubs, &push, &laptop).unwrap());
        assert_eq!(epoch(), 2);

        std::fs::write(push.join("epoch"), b"seven").unwrap();
        let refused = unpair_hub(&hubs, &push, &desktop).unwrap_err();
        assert_eq!(refused.code, "push_epoch_failed");
        assert_eq!(hub_store::load(&hubs).unwrap().hubs.len(), 1);
    }

    const LAPTOP: &str = "SHA256:laptop";
    const DESKTOP: &str = "SHA256:desktop";
    const KEY: &str =
        "-----BEGIN OPENSSH PRIVATE KEY-----\nbody\n-----END OPENSSH PRIVATE KEY-----";

    /// A phone paired with `hubs`, with the pairing key and one key per server.
    /// A server is its id, whether it was paired, and who granted it.
    fn phone(root: &Path, hubs: &[&str], servers: &[(&str, bool, Option<&str>)]) -> PairingStores {
        let config = root.join("config");
        let stores = PairingStores {
            servers: config.join("servers.json"),
            keys: config.join("identities"),
            hubs: config.join(hub_store::HUB_STORE_FILE),
            push: root.join("push"),
        };
        let mut document = hub_store::HubDocument::default();
        for id in hubs {
            hub_store::upsert(&mut document, paired(id, id)).unwrap();
        }
        hub_store::save(&stores.hubs, &document).unwrap();
        identity_store::pairing_identity(&stores.keys, || Ok(KEY.to_string())).unwrap();
        for (id, paired, granted_by) in servers {
            let entry = server_store::ServerEntry {
                id: id.to_string(),
                label: id.to_string(),
                host: format!("{id}.example"),
                port: 22,
                username: "dev".to_string(),
                host_key_fingerprint: "SHA256:pin".to_string(),
                paired: *paired,
                attach_key_confinement: server_store::KeyConfinement::default(),
                granted_by: granted_by.map(str::to_string),
            };
            server_store::upsert(&stores.servers, entry).unwrap();
            identity_store::store(&stores.keys, id, KeyRole::Attach, KEY).unwrap();
        }
        stores
    }

    /// The servers still listed. Each must still have its key, and each of
    /// `all` that is gone must not.
    fn servers_left(stores: &PairingStores, all: &[(&str, bool, Option<&str>)]) -> Vec<String> {
        let left: Vec<String> = server_store::load(&stores.servers)
            .unwrap()
            .servers
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        for (id, ..) in all {
            assert_eq!(
                identity_store::has_key(&stores.keys, id, KeyRole::Attach),
                left.iter().any(|kept| kept == id),
                "{id}: a server and its key stay or go together"
            );
        }
        left
    }

    fn hubs_left(stores: &PairingStores) -> Vec<String> {
        let document = hub_store::load(&stores.hubs).unwrap();
        document.hubs.into_iter().map(|entry| entry.id).collect()
    }

    /// Whether the next pairing would still use the key this phone has now.
    fn keeps_pairing_key(stores: &PairingStores) -> bool {
        let next = format!("{KEY}\nminted");
        identity_store::pairing_identity(&stores.keys, || Ok(next)).unwrap() == KEY
    }

    /// #1418: the laptop removing this phone took the desktop's servers and the
    /// key the desktop's records are filed under.
    #[test]
    fn a_computers_refusal_takes_only_what_that_computer_granted() {
        let root = tempfile::tempdir().unwrap();
        let servers = [
            ("laptop-box", true, Some(LAPTOP)),
            ("desktop-box", true, Some(DESKTOP)),
            ("typed", false, None),
        ];
        let stores = phone(root.path(), &[LAPTOP, DESKTOP], &servers);

        take_back_grant(&stores, LAPTOP).unwrap();

        assert_eq!(servers_left(&stores, &servers), ["desktop-box", "typed"]);
        assert_eq!(hubs_left(&stores), [DESKTOP]);
        assert!(keeps_pairing_key(&stores));

        take_back_grant(&stores, DESKTOP).unwrap();

        assert_eq!(servers_left(&stores, &servers), ["typed"]);
        assert!(hubs_left(&stores).is_empty());
        assert!(!keeps_pairing_key(&stores));
    }

    /// A server with no computer on record may be the other computer's, so it
    /// stays until no computer is left that could have granted it.
    #[test]
    fn a_server_with_no_computer_on_record_goes_with_the_last_computer() {
        let root = tempfile::tempdir().unwrap();
        let servers = [("unattributed", true, None), ("typed", false, None)];
        let stores = phone(root.path(), &[LAPTOP, DESKTOP], &servers);

        take_back_grant(&stores, LAPTOP).unwrap();
        assert_eq!(servers_left(&stores, &servers), ["unattributed", "typed"]);

        take_back_grant(&stores, DESKTOP).unwrap();
        assert_eq!(servers_left(&stores, &servers), ["typed"]);
        assert!(!keeps_pairing_key(&stores));
    }

    /// Forgetting a computer on the phone leaves the servers it granted, and
    /// that computer still files this phone under the pairing key.
    #[test]
    fn a_forgotten_computers_servers_outlive_the_last_refusal() {
        let root = tempfile::tempdir().unwrap();
        let servers = [
            ("laptop-box", true, Some(LAPTOP)),
            ("desktop-box", true, Some(DESKTOP)),
        ];
        let stores = phone(root.path(), &[LAPTOP, DESKTOP], &servers);
        assert!(unpair_hub(&stores.hubs, &stores.push, DESKTOP).unwrap());

        take_back_grant(&stores, LAPTOP).unwrap();

        assert_eq!(servers_left(&stores, &servers), ["desktop-box"]);
        assert!(keeps_pairing_key(&stores));
    }

    /// The computer's entry is what asks again, so it goes last: the next
    /// refusal finishes a cleanup that failed part-way.
    #[test]
    fn a_cleanup_that_failed_is_finished_by_the_next_refusal() {
        let root = tempfile::tempdir().unwrap();
        let servers = [("laptop-box", true, Some(LAPTOP))];
        let stores = phone(root.path(), &[LAPTOP], &servers);
        // A folder where the key file should be cannot be removed as a file.
        let pairing_key = stores.keys.join("pairing-identity.key");
        std::fs::remove_file(&pairing_key).unwrap();
        std::fs::create_dir(&pairing_key).unwrap();

        assert!(take_back_grant(&stores, LAPTOP).is_err());
        assert_eq!(hubs_left(&stores), [LAPTOP]);

        std::fs::remove_dir(&pairing_key).unwrap();
        take_back_grant(&stores, LAPTOP).unwrap();
        assert!(servers_left(&stores, &servers).is_empty());
        assert!(hubs_left(&stores).is_empty());
    }
}
