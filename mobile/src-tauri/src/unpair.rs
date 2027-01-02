//! Taking a paired computer off this phone.
//!
//! There are two ways. A person forgets the computer here: only what this phone
//! knows about the computer goes ([`unpair_hub`]), because the servers it
//! granted keep working without it. Or the computer removed this phone and
//! answers with a refusal: what it granted goes too ([`take_back_grant`]).

use crate::{hub_store, identity_store, layout_store, push_key, server_store, CommandError};
use std::path::PathBuf;

/// Where this phone keeps what a pairing gives it.
pub(crate) struct PairingStores {
    /// The server list ([`server_store`]).
    pub servers: PathBuf,
    /// The SSH keys, per server and the pairing key ([`identity_store`]).
    pub keys: PathBuf,
    /// The paired computers ([`hub_store`]).
    pub hubs: PathBuf,
    /// The sidebar each computer last sent ([`layout_store`]).
    pub layouts: PathBuf,
    /// The push key folder ([`push_key`]).
    pub push: PathBuf,
}

/// Whether an answer from a computer's hub takes back what it granted this
/// phone ([`take_back_grant`]).
///
/// Only the hub's removal notice does. It is a clean TLS close before any
/// answer, which a phone hub sends only for a token it removed, and only
/// because this phone's greeting asks for `removal_notice` (#1417,
/// `end_unaccepted` in `crates/dure-app/phone-hub/src/listener.rs`). The phone
/// reads it as `hub_refused`. Nothing else may cost a pairing:
/// - an unknown or lost token ends without the notice and reads as unreachable;
/// - a reset computer has a new identity and fails the pin;
/// - a lost network, a restarted relay or a timeout says nothing about this
///   phone.
pub(crate) fn takes_back_grant(code: &str) -> bool {
    code == crate::hub_client::HubClientError::Refused.code()
}

/// Drops what computer `hub_id` gave this phone, because that computer removed
/// the phone: it refused `refused_token`. Called under the device reset guard.
///
/// Nothing goes when this phone no longer holds that token for that computer.
/// It paired with the computer again, or forgot it, while the refused
/// connection was open: the refusal is about a pairing that is already gone.
///
/// - The servers only it granted go, with their keys: it has taken the phone's
///   key off them, and the phone cannot put it back. Servers another computer
///   granted and typed-in ones stay.
/// - A paired server with no computer on record ([`ServerEntry::granted_by`])
///   stays while another computer is paired and goes with the last one. A dead
///   row can be deleted by hand; a working one comes back only at the desk of
///   the computer that granted it.
/// - The pairing key goes once nothing paired is left. Until then another
///   computer files this phone under it ([`identity_store::pairing_identity`]),
///   and a new key would leave the old one on that computer's servers when it
///   removes this phone. Pairing again with the computer that refused is safe
///   under the same key: it groups its records of a phone by that key.
///
/// The computer's own entry goes last. It is what asks the computer again, so a
/// cleanup that failed part-way is finished by the next refusal.
///
/// [`ServerEntry::granted_by`]: server_store::ServerEntry::granted_by
pub(crate) fn take_back_grant(
    stores: &PairingStores,
    hub_id: &str,
    refused_token: &str,
) -> Result<(), CommandError> {
    let hubs = hub_store::load(&stores.hubs)?.hubs;
    if !hubs
        .iter()
        .any(|hub| hub.id == hub_id && hub.token == refused_token)
    {
        return Ok(());
    }
    let last_computer = hubs.iter().all(|hub| hub.id == hub_id);

    let mut document = server_store::load(&stores.servers)?;
    for id in &server_store::take_back(&mut document, hub_id, last_computer) {
        identity_store::forget(&stores.keys, id)?;
    }
    server_store::save(&stores.servers, &document)?;

    if last_computer && !document.servers.iter().any(|server| server.paired) {
        identity_store::forget_pairing_identity(&stores.keys)?;
    }
    unpair_hub(stores, hub_id)?;
    Ok(())
}

/// Takes computer `id` out of the paired computers. `true` when it was there.
///
/// The push epoch rises first ([`push_key::supersede`]): a computer no longer
/// paired keeps no grant to send this phone alerts, and an epoch that cannot
/// rise keeps the computer listed rather than claim it was cut off. Every
/// removal of a paired computer goes through here. Called under the device
/// reset guard.
pub(crate) fn unpair_hub(stores: &PairingStores, id: &str) -> Result<bool, CommandError> {
    let mut document = hub_store::load(&stores.hubs)?;
    if !document.hubs.iter().any(|entry| entry.id == id) {
        return Ok(false);
    }
    push_key::supersede(&stores.push).map_err(|message| CommandError {
        code: "push_epoch_failed".to_string(),
        message,
    })?;
    hub_store::remove(&mut document, id);
    hub_store::save(&stores.hubs, &document)?;
    crate::work_catalog::WORK.forget(id);
    forget_layout(stores, id);
    Ok(true)
}

/// Drops the sidebar computer `id` last sent. The session list shows only what
/// a remembered sidebar places, so one left behind hides sessions on the
/// servers that stay.
///
/// Best effort: the computer is already gone from the list, and an error would
/// tell the person that it is not.
fn forget_layout(stores: &PairingStores, id: &str) {
    let Ok(mut remembered) = layout_store::load_or_reset(&stores.layouts) else {
        return;
    };
    if layout_store::forget(&mut remembered, id) {
        let _ = layout_store::save(&stores.layouts, &remembered);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use identity_store::KeyRole;
    use std::path::Path;

    /// The token every computer in these tests gave this phone.
    const TOKEN: &str = "token-1";

    /// Only the removal notice (`hub_refused`) takes a grant back. Every other
    /// way a computer can fail to answer keeps the pairing, so a lost network,
    /// a reset computer or a lost device list never makes the person pair again.
    #[test]
    fn only_the_removal_notice_takes_a_grant_back() {
        use crate::hub_client::HubClientError;

        assert!(takes_back_grant(HubClientError::Refused.code()));
        for kept in [
            HubClientError::Unreachable("the connection ended".to_string()),
            HubClientError::NotThisMachine("another certificate".to_string()),
            HubClientError::Protocol("a broken frame".to_string()),
            HubClientError::UnusablePin,
            HubClientError::OfferSpent,
            HubClientError::ComputerOffline,
            HubClientError::RelayRequired,
            HubClientError::PhoneOutdated,
        ] {
            assert!(!takes_back_grant(kept.code()), "{}", kept.code());
        }
    }

    fn paired(id: &str) -> hub_store::HubEntry {
        hub_store::HubEntry {
            id: id.to_string(),
            box_label: id.to_string(),
            endpoint: "192.168.0.12:47823".to_string(),
            fingerprint: id.to_string(),
            token: TOKEN.to_string(),
            relay_endpoint: Some("relay.example:8787".to_string()),
            server_id: Some("server-1".to_string()),
            push_registration: Some(dure_hub_protocol::push::PUSH_REGISTRATION_VERSION),
            account: None,
            device_id: None,
            boxes: Vec::new(),
            held_hosts: false,
            told_hosts: Vec::new(),
            offline_since_unix_ms: None,
            direct_hosts: None,
        }
    }

    /// #660: a forgotten computer keeps no grant. The push epoch rises
    /// before its entry leaves the store, and an epoch that cannot rise
    /// keeps the computer listed.
    #[test]
    fn unpairing_a_computer_raises_the_push_epoch_before_its_entry_goes() {
        use dure_hub_protocol::push::PushPreference;
        let root = tempfile::tempdir().unwrap();
        let [early, laptop, desktop] = [b"early".as_slice(), b"laptop", b"desktop"]
            .map(dure_hub_protocol::fingerprint::of_der);
        let stores = phone(root.path(), &[&early, &laptop, &desktop], &[]);
        let push = &stores.push;
        let epoch = || push_key::PushKey::load_or_create(push).unwrap().epoch();

        // Before any alert was granted there is no epoch to raise.
        assert!(!unpair_hub(&stores, "SHA256:unknown").unwrap());
        assert!(unpair_hub(&stores, &early).unwrap());
        assert!(!push.exists());

        let mut key = push_key::PushKey::load_or_create(push).unwrap();
        key.prepare_grants(push, PushPreference::All).unwrap();
        assert_eq!(epoch(), 1);
        assert!(unpair_hub(&stores, &laptop).unwrap());
        assert_eq!(epoch(), 2);
        assert_eq!(hubs_left(&stores), std::slice::from_ref(&desktop));
        // A computer no longer listed raises nothing.
        assert!(!unpair_hub(&stores, &laptop).unwrap());
        assert_eq!(epoch(), 2);

        std::fs::write(push.join("epoch"), b"seven").unwrap();
        let refused = unpair_hub(&stores, &desktop).unwrap_err();
        assert_eq!(refused.code, "push_epoch_failed");
        assert_eq!(hubs_left(&stores), [desktop]);
    }

    const LAPTOP: &str = "SHA256:laptop";
    const DESKTOP: &str = "SHA256:desktop";
    const KEY: &str =
        "-----BEGIN OPENSSH PRIVATE KEY-----\nbody\n-----END OPENSSH PRIVATE KEY-----";

    /// A server's id, whether it was paired, and who granted it.
    type Server<'a> = (&'a str, bool, &'a [&'a str]);

    /// A phone paired with `hubs`, with the pairing key, one key per server and
    /// each computer's sidebar.
    fn phone(root: &Path, hubs: &[&str], servers: &[Server]) -> PairingStores {
        let config = root.join("config");
        let stores = PairingStores {
            servers: config.join("servers.json"),
            keys: config.join("identities"),
            hubs: config.join(hub_store::HUB_STORE_FILE),
            layouts: config.join("layouts.json"),
            push: root.join("push"),
        };
        let mut document = hub_store::HubDocument::default();
        let mut layouts = layout_store::LayoutDocument::default();
        for id in hubs {
            hub_store::upsert(&mut document, paired(id)).unwrap();
            let sidebar = layout_store::HubLayout {
                placements: Default::default(),
                desktop_order: vec!["Main".to_string()],
            };
            layout_store::remember(&mut layouts, id, Some(sidebar)).unwrap();
        }
        hub_store::save(&stores.hubs, &document).unwrap();
        layout_store::save(&stores.layouts, &layouts).unwrap();
        identity_store::pairing_identity(&stores.keys, || Ok(KEY.to_string())).unwrap();
        for (id, paired, granted_by) in servers {
            let entry = server_store::ServerEntry {
                id: id.to_string(),
                computer_id: None,
                label: id.to_string(),
                host: format!("{id}.example"),
                port: 22,
                username: "dev".to_string(),
                host_key_fingerprint: "SHA256:pin".to_string(),
                paired: *paired,
                attach_key_confinement: server_store::KeyConfinement::default(),
                granted_by: granted_by.iter().map(|id| id.to_string()).collect(),
                label_given: false,
            };
            server_store::upsert(&stores.servers, entry).unwrap();
            identity_store::store(&stores.keys, id, KeyRole::Attach, KEY).unwrap();
        }
        stores
    }

    /// The servers still listed. Each must still have its key, and each of
    /// `all` that is gone must not.
    fn servers_left(stores: &PairingStores, all: &[Server]) -> Vec<String> {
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

    /// The computers still listed. Each must still have its sidebar, and no
    /// other computer may.
    fn hubs_left(stores: &PairingStores) -> Vec<String> {
        let document = hub_store::load(&stores.hubs).unwrap();
        let left: Vec<String> = document.hubs.into_iter().map(|entry| entry.id).collect();
        let layouts = layout_store::load(&stores.layouts).unwrap().hubs;
        assert_eq!(layouts.len(), left.len());
        assert!(left.iter().all(|id| layouts.contains_key(id)));
        left
    }

    /// Whether the next pairing would still use the key this phone has now.
    fn keeps_pairing_key(stores: &PairingStores) -> bool {
        let next = format!("{KEY}\nminted");
        identity_store::pairing_identity(&stores.keys, || Ok(next)).unwrap() == KEY
    }

    #[test]
    fn either_computer_removing_the_phone_keeps_the_other_build_and_key() {
        for (gone, kept) in [(LAPTOP, DESKTOP), (DESKTOP, LAPTOP)] {
            let root = tempfile::tempdir().unwrap();
            let stores = phone(
                root.path(),
                &[LAPTOP, DESKTOP],
                &[("build", true, &[LAPTOP])],
            );
            let mut other = server_store::load(&stores.servers)
                .unwrap()
                .servers
                .remove(0);
            other.username = "another".into();
            other.granted_by = vec![DESKTOP.into()];
            let rows = server_store::adopt(&stores.servers, vec![other])
                .unwrap()
                .servers;
            assert_eq!(rows.len(), 2);
            identity_store::store(&stores.keys, &rows[1].id, KeyRole::Attach, KEY).unwrap();
            take_back_grant(&stores, gone, TOKEN).unwrap();
            let left = servers_left(
                &stores,
                &[("build", true, &[LAPTOP]), (&rows[1].id, true, &[DESKTOP])],
            );
            assert_eq!(
                left,
                [rows
                    .iter()
                    .find(|row| row.granted_by == [kept])
                    .unwrap()
                    .id
                    .clone()]
            );
            assert_eq!(hubs_left(&stores), [kept]);
        }
    }

    /// #1418: the laptop removing this phone took the desktop's servers and the
    /// key the desktop's records are filed under.
    #[test]
    fn a_computers_refusal_takes_only_what_that_computer_granted() {
        let root = tempfile::tempdir().unwrap();
        let servers: [Server; 4] = [
            ("laptop-box", true, &[LAPTOP]),
            ("desktop-box", true, &[DESKTOP]),
            ("shared-box", true, &[LAPTOP, DESKTOP]),
            ("typed", false, &[]),
        ];
        let stores = phone(root.path(), &[LAPTOP, DESKTOP], &servers);

        take_back_grant(&stores, LAPTOP, TOKEN).unwrap();

        assert_eq!(
            servers_left(&stores, &servers),
            ["desktop-box", "shared-box", "typed"]
        );
        assert_eq!(hubs_left(&stores), [DESKTOP]);
        assert!(keeps_pairing_key(&stores));

        take_back_grant(&stores, DESKTOP, TOKEN).unwrap();

        assert_eq!(servers_left(&stores, &servers), ["typed"]);
        assert!(hubs_left(&stores).is_empty());
        assert!(!keeps_pairing_key(&stores));
    }

    /// A server with no computer on record may be the other computer's, so it
    /// stays until no computer is left that could have granted it.
    #[test]
    fn a_server_with_no_computer_on_record_goes_with_the_last_computer() {
        let root = tempfile::tempdir().unwrap();
        let servers: [Server; 2] = [("unattributed", true, &[]), ("typed", false, &[])];
        let stores = phone(root.path(), &[LAPTOP, DESKTOP], &servers);

        take_back_grant(&stores, LAPTOP, TOKEN).unwrap();
        assert_eq!(servers_left(&stores, &servers), ["unattributed", "typed"]);

        take_back_grant(&stores, DESKTOP, TOKEN).unwrap();
        assert_eq!(servers_left(&stores, &servers), ["typed"]);
        assert!(!keeps_pairing_key(&stores));
    }

    /// Forgetting a computer on the phone leaves the servers it granted, and
    /// that computer still files this phone under the pairing key.
    #[test]
    fn a_forgotten_computers_servers_outlive_the_last_refusal() {
        let root = tempfile::tempdir().unwrap();
        let servers: [Server; 2] = [
            ("laptop-box", true, &[LAPTOP]),
            ("desktop-box", true, &[DESKTOP]),
        ];
        let stores = phone(root.path(), &[LAPTOP, DESKTOP], &servers);
        assert!(unpair_hub(&stores, DESKTOP).unwrap());

        take_back_grant(&stores, LAPTOP, TOKEN).unwrap();

        assert_eq!(servers_left(&stores, &servers), ["desktop-box"]);
        assert!(keeps_pairing_key(&stores));
    }

    /// A refusal that reaches the phone after it paired with that computer
    /// again, or forgot it, is about the earlier pairing. It takes nothing.
    #[test]
    fn a_refusal_of_a_pairing_that_is_gone_takes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let servers: [Server; 2] = [
            ("laptop-box", true, &[LAPTOP]),
            ("desktop-box", true, &[DESKTOP]),
        ];
        let stores = phone(root.path(), &[LAPTOP, DESKTOP], &servers);

        take_back_grant(&stores, LAPTOP, "token-0").unwrap();
        assert!(unpair_hub(&stores, DESKTOP).unwrap());
        take_back_grant(&stores, DESKTOP, TOKEN).unwrap();

        assert_eq!(
            servers_left(&stores, &servers),
            ["laptop-box", "desktop-box"]
        );
        assert_eq!(hubs_left(&stores), [LAPTOP]);
        assert!(keeps_pairing_key(&stores));
    }

    /// The computer's entry is what asks again, so it goes last: the next
    /// refusal finishes a cleanup that failed part-way.
    #[test]
    fn a_cleanup_that_failed_is_finished_by_the_next_refusal() {
        let root = tempfile::tempdir().unwrap();
        let servers: [Server; 1] = [("laptop-box", true, &[LAPTOP])];
        let stores = phone(root.path(), &[LAPTOP], &servers);
        // A folder where the key file should be cannot be removed as a file.
        let pairing_key = stores.keys.join("pairing-identity.key");
        std::fs::remove_file(&pairing_key).unwrap();
        std::fs::create_dir(&pairing_key).unwrap();

        assert!(take_back_grant(&stores, LAPTOP, TOKEN).is_err());
        assert_eq!(hubs_left(&stores), [LAPTOP]);

        std::fs::remove_dir(&pairing_key).unwrap();
        take_back_grant(&stores, LAPTOP, TOKEN).unwrap();
        assert!(servers_left(&stores, &servers).is_empty());
        assert!(hubs_left(&stores).is_empty());
    }
}
