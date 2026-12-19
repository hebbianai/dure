//! Which host key each server has proved to this app that it holds (#2247).
//!
//! A backend profile can pin several keys, and not all of them need be its
//! server's: an address that changed hands leaves both machines' filed. So a
//! new connection is first tried with one of them alone, and the server that
//! answers on it has proved that one. One that doesn't is tried with all the
//! profile pins, as every connection was before. A host key is checked before
//! anybody signs in, so a key that isn't the server's costs no login.
//!
//! A proof is kept for this run of the app alone, and ends with what it was
//! made with: the pinned keys, the address, the user and the port. A
//! connection that ends says nothing against it.

use dure_backend_client::pinned_keys::PinnedKey;
use dure_backend_client::{pinned_keys_of, SelectedProfile};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use tokio::sync::watch;

/// How often a key is tried before the next one is: the way to the server can
/// fail for a moment, and then says nothing of the key.
const TRIES_OF_A_KEY: usize = 2;

/// A server and the host key it proved that it holds.
#[derive(Clone, Debug)]
pub(crate) struct ProvenServer {
    /// The profile it was reached by.
    pub(crate) selected: SelectedProfile,
    pub(crate) key: PinnedKey,
}

/// The tries, of keys in the order a profile pins them, that the server
/// answered without.
type Missed = BTreeMap<String, (SelectedProfile, usize)>;

#[derive(Default)]
pub(super) struct ProvenServers {
    proven: watch::Sender<BTreeMap<String, ProvenServer>>,
    missed: Mutex<Missed>,
}

impl ProvenServers {
    /// What is proven, by profile.
    pub(super) fn follow(&self) -> watch::Receiver<BTreeMap<String, ProvenServer>> {
        self.proven.subscribe()
    }

    /// Forgets what isn't so any more now that `selected` is what its profile
    /// says, and the catalog lists `profile_ids`.
    pub(super) fn keep_only(&self, selected: &SelectedProfile, profile_ids: &BTreeSet<String>) {
        let stands = |id: &String, made_with: &SelectedProfile| {
            profile_ids.contains(id)
                && (*id != selected.profile.id || made_with.same_connection_identity(selected))
        };
        self.proven.send_if_modified(|proven| {
            let before = proven.len();
            proven.retain(|id, server| stands(id, &server.selected));
            proven.len() != before
        });
        self.missed()
            .retain(|id, (made_with, _)| stands(id, made_with));
    }

    /// The key to try a new connection with: the one the server proved, or the
    /// next it may prove. None for this computer's own backend, and where no
    /// key the profile pins by itself is the server's.
    pub(super) fn key_to_try(&self, selected: &SelectedProfile) -> Option<PinnedKey> {
        selected.ssh_references.as_ref()?;
        if let Some(server) = self.proven.borrow().get(&selected.profile.id) {
            return Some(server.key.clone());
        }
        let missed = self
            .missed()
            .get(&selected.profile.id)
            .map_or(0, |(_, missed)| *missed);
        pinned_keys_of(selected)
            .ok()?
            .into_iter()
            .nth(missed / TRIES_OF_A_KEY)
    }

    /// The server of `selected` answered on a connection held to `key`.
    pub(super) fn proved(&self, selected: &SelectedProfile, key: &PinnedKey) {
        let id = &selected.profile.id;
        self.missed().remove(id);
        self.proven.send_if_modified(|proven| {
            if proven.get(id).is_some_and(|server| server.key == *key) {
                return false;
            }
            let server = ProvenServer {
                selected: selected.clone(),
                key: key.clone(),
            };
            proven.insert(id.clone(), server);
            true
        });
    }

    /// The server of `selected` didn't answer with the one key it was tried
    /// with, and then did with all of them: it may be another machine.
    pub(super) fn did_not_prove(&self, selected: &SelectedProfile) {
        let id = &selected.profile.id;
        self.proven
            .send_if_modified(|proven| proven.remove(id).is_some());
        self.missed()
            .entry(id.clone())
            .or_insert_with(|| (selected.clone(), 0))
            .1 += 1;
    }

    fn missed(&self) -> MutexGuard<'_, Missed> {
        self.missed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::super::one_machine::tests::{both, home, server, FIRST, SECOND};
    use super::super::{DureBackendRouteV1, DureBackendTransportState};
    use super::*;
    use dure_backend_client::test_support::{ssh_selected, write_owner_file};
    use dure_backend_client::ProfileEndpoint;
    use serde_json::json;
    use std::path::Path;

    /// One request to the server, over a new connection or the kept one.
    async fn ask(state: &DureBackendTransportState, root: &Path) -> Result<(), String> {
        let route = DureBackendRouteV1::Selected {
            profile_id: Some("remote".into()),
        };
        let body = json!({ "schemaVersion": 1 });
        state
            .request(root, &route, "phone_hub.status", body, None)
            .await
            .map(|_| ())
            .map_err(|error| error.code().to_owned())
    }

    fn proven(state: &DureBackendTransportState) -> Option<String> {
        let proven = state.proven_servers();
        let server = proven.borrow().get("remote").map(|it| it.key.blob.clone());
        server
    }

    /// The keys each `ssh` since the last look was given.
    fn tried(root: &Path) -> Vec<String> {
        let given = std::fs::read_to_string(root.join("tried")).unwrap_or_default();
        let _ = std::fs::remove_file(root.join("tried"));
        given
            .lines()
            .filter_map(|line| line.split(' ').nth(2).map(str::to_owned))
            .collect()
    }

    fn pin(root: &Path, copy: &str) {
        let next = root.join("next");
        write_owner_file(&next, copy.as_bytes(), false);
        std::fs::rename(next, root.join("known-hosts")).unwrap();
    }

    /// The connection of an ordinary request proves the key, and no other is
    /// made for it.
    #[tokio::test]
    async fn the_first_answer_proves_the_key_the_connection_was_held_to() {
        let home = home();
        let state = server(home.path(), FIRST, &both());
        let mut heard = state.proven_servers();
        ask(&state, home.path()).await.unwrap();
        ask(&state, home.path()).await.unwrap();
        assert_eq!(proven(&state).as_deref(), Some(FIRST));
        assert_eq!(tried(home.path()), [FIRST]);
        // Each answer proves it again, and nobody is told twice.
        assert!(heard.has_changed().unwrap());
        heard.mark_unchanged();
        ask(&state, home.path()).await.unwrap();
        assert!(!heard.has_changed().unwrap());
        state.close().await;
    }

    /// The server is reached whichever of the pinned keys it holds. Nothing is
    /// said of it until it proved the one it does hold.
    #[tokio::test]
    async fn a_key_that_is_not_the_server_s_costs_a_try_and_no_answer() {
        let home = home();
        let state = server(home.path(), SECOND, &both());
        for _ in 0..TRIES_OF_A_KEY {
            ask(&state, home.path()).await.unwrap();
            assert_eq!(proven(&state), None);
            assert_eq!(tried(home.path()), [FIRST, FIRST, SECOND]);
            state.close().await;
        }
        // Then each new connection is held to that one.
        for _ in 0..2 {
            ask(&state, home.path()).await.unwrap();
            assert_eq!(proven(&state).as_deref(), Some(SECOND));
            assert_eq!(tried(home.path()), [SECOND]);
            state.close().await;
        }
    }

    /// With no key left to try it is reached as it always was.
    #[tokio::test]
    async fn a_server_no_pinned_key_tells_is_reached_and_never_proven() {
        let home = home();
        let pins = "build.example.test ssh-ed25519 AAAAfirst\n* ssh-rsa AAAAsecond\n";
        let state = server(home.path(), SECOND, pins);
        for _ in 0..TRIES_OF_A_KEY {
            ask(&state, home.path()).await.unwrap();
            assert_eq!(tried(home.path()), [FIRST, FIRST, SECOND]);
            state.close().await;
        }
        ask(&state, home.path()).await.unwrap();
        assert_eq!(tried(home.path()), [FIRST, SECOND]);
        assert_eq!(proven(&state), None);
        state.close().await;
    }

    /// As after sleep. The request goes over a new connection, held to the key
    /// the server proved before.
    #[tokio::test]
    async fn a_connection_that_ended_says_nothing_against_the_proof() {
        let home = home();
        let state = server(home.path(), FIRST, &both());
        std::fs::write(home.path().join("once"), b"").unwrap();
        ask(&state, home.path()).await.unwrap();
        ask(&state, home.path()).await.unwrap();
        assert_eq!(proven(&state).as_deref(), Some(FIRST));
        assert_eq!(tried(home.path()), [FIRST, FIRST]);
        state.close().await;
    }

    /// The address changed hands while the app ran, and both machines are
    /// pinned: the request arrives, and the old proof is gone.
    #[tokio::test]
    async fn another_machine_at_the_address_ends_the_proof() {
        let home = home();
        let state = server(home.path(), FIRST, &both());
        std::fs::write(home.path().join("once"), b"").unwrap();
        ask(&state, home.path()).await.unwrap();
        let ssh = home.path().join("ssh-fixture");
        let script = std::fs::read_to_string(&ssh).unwrap();
        std::fs::write(&ssh, script.replace(FIRST, SECOND)).unwrap();
        ask(&state, home.path()).await.unwrap();
        assert_eq!(proven(&state), None);
        assert_eq!(tried(home.path()), [FIRST, FIRST, FIRST, SECOND]);
        state.close().await;
    }

    /// A server that is away has proved nothing else. One whose pins changed has
    /// to prove itself anew.
    #[tokio::test]
    async fn a_proof_outlasts_the_server_and_ends_with_the_pinned_keys() {
        let home = home();
        let state = server(home.path(), FIRST, &both());
        ask(&state, home.path()).await.unwrap();
        state.close().await;
        let ssh = home.path().join("ssh-fixture");
        let script = std::fs::read_to_string(&ssh).unwrap();
        std::fs::write(&ssh, script.replace(FIRST, "AAAAnobody")).unwrap();
        ask(&state, home.path()).await.unwrap_err();
        assert_eq!(proven(&state).as_deref(), Some(FIRST));

        pin(home.path(), "build.example.test ssh-rsa AAAAsecond\n");
        ask(&state, home.path()).await.unwrap_err();
        assert_eq!(proven(&state), None);
    }

    /// The address, the user and the port are the profile's, and a profile that
    /// was removed has none.
    #[test]
    fn a_proof_ends_with_its_profile() {
        let selected = || {
            ssh_selected(ProfileEndpoint::UnixSocket {
                path: "/srv/dure/control-plane.sock".into(),
            })
        };
        let key = PinnedKey {
            key_type: "ssh-ed25519".into(),
            blob: FIRST.into(),
        };
        let listed = |id: &str| BTreeSet::from([id.to_owned()]);
        let mut moved = selected();
        let dure_backend_client::ProfileTransport::Ssh { user, .. } = &mut moved.profile.transport
        else {
            unreachable!("an SSH profile")
        };
        user.push_str("-2");
        let id = selected().profile.id;
        for (now, ids, stands) in [
            (selected(), listed(&id), true),
            (moved, listed(&id), false),
            (selected(), listed("another"), false),
        ] {
            let servers = ProvenServers::default();
            servers.proved(&selected(), &key);
            servers.keep_only(&now, &ids);
            assert_eq!(servers.follow().borrow().contains_key(&id), stands);
        }
    }
}
