//! Which host key each server has proved to this app that it holds (#2247).
//!
//! A backend profile can pin several keys, and not all of them need be its
//! server's: an address that changed hands leaves both machines' filed. So a
//! new connection is first tried with one of them alone, and the server that
//! answers on it has proved that one. One that doesn't is tried with all the
//! profile pins, as every connection was before. A host key is checked before
//! anybody signs in there, so a key that isn't the server's costs no login.
//!
//! Over a route it costs one at the jump host, which each new connection signs in
//! to first. There one key is tried once, and where that was a key something was
//! allowed for, one other. After that none is for the rest of the app's run, and
//! the server stays without a proof.
//!
//! A proof is kept for this run of the app alone, and ends with what it was
//! made with: the pinned keys, the address, the user and the port. A
//! connection that ends says nothing against it.

use dure_backend_client::pinned_keys::PinnedKey;
use dure_backend_client::{pinned_keys_of, SelectedProfile};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::timeout;

/// How often a key is tried before the next one is: the way to the server can
/// fail for a moment, and then says nothing of the key.
const TRIES_OF_A_KEY: usize = 2;

// A slow keychain must not block the first connection.
const PREFERENCE_WAIT: Duration = Duration::from_secs(2);

/// A server and the host key it proved that it holds.
#[derive(Clone, Debug)]
pub(crate) struct ProvenServer {
    /// The profile it was reached by.
    pub(crate) selected: SelectedProfile,
    pub(crate) key: PinnedKey,
}

pub(crate) type PreferredKeys = BTreeMap<String, BTreeSet<[u8; 32]>>;

pub(crate) fn key_digest(key: &PinnedKey) -> [u8; 32] {
    let bytes = serde_json::to_vec(&(&key.key_type, &key.blob)).expect("two strings");
    Sha256::digest(bytes).into()
}

struct Tries {
    selected: SelectedProfile,
    // Reordering the pins must not give an exhausted key more tries.
    missed: BTreeMap<[u8; 32], usize>,
    // Overlapping connections share this allocation until a miss or proof.
    current: Option<Arc<PinnedKey>>,
}

/// Whether each connection to `selected` first signs in somewhere else, or runs a
/// command of the person's own: it follows an SSH config alias's route.
fn goes_over_a_route(selected: &SelectedProfile) -> bool {
    let references = selected.ssh_references.as_ref();
    references.is_some_and(|references| references.ssh_config_alias.is_some())
}

pub(super) struct ProvenServers {
    proven: watch::Sender<BTreeMap<String, ProvenServer>>,
    tries: Mutex<BTreeMap<String, Tries>>,
    preferred: watch::Sender<Option<PreferredKeys>>,
}

impl Default for ProvenServers {
    fn default() -> Self {
        Self {
            proven: watch::Sender::default(),
            tries: Mutex::default(),
            preferred: watch::channel(Some(PreferredKeys::new())).0,
        }
    }
}

impl super::DureBackendTransportState {
    pub(crate) fn prefer_keys(&self, keys: PreferredKeys) {
        self.proven.preferred.send_replace(Some(keys));
    }

    // Give the initial read a head start on the first SSH request.
    pub(crate) fn loading_key_preferences(&self) -> impl FnOnce() + 'static {
        let preferred = self.proven.preferred.clone();
        preferred.send_replace(None);
        move || finish_loading(&preferred)
    }
}

// Release all waiters without overwriting preferences that arrived meanwhile.
fn finish_loading(preferred: &watch::Sender<Option<PreferredKeys>>) {
    preferred.send_if_modified(|keys| {
        let pending = keys.is_none();
        keys.get_or_insert_default();
        pending
    });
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
        let mut tries = self.tries();
        self.proven.send_if_modified(|proven| {
            let before = proven.len();
            proven.retain(|id, server| stands(id, &server.selected));
            proven.len() != before
        });
        tries.retain(|id, tried| {
            stands(id, &tried.selected)
                || goes_over_a_route(&tried.selected)
                    && !tried.missed.is_empty()
                    && profile_ids.contains(id)
        });
    }

    /// Preferences only order keys this profile already pins.
    pub(super) async fn key_to_try(&self, selected: &SelectedProfile) -> Option<Arc<PinnedKey>> {
        selected.ssh_references.as_ref()?;
        let mut preferences = self.preferred.subscribe();
        if timeout(PREFERENCE_WAIT, preferences.wait_for(Option::is_some))
            .await
            .is_err()
        {
            finish_loading(&self.preferred);
        }
        let keys = preferences.borrow();
        let id = &selected.profile.id;
        let preferred = keys.as_ref()?.get(id);
        let pins = pinned_keys_of(selected).ok()?;
        let mut tries = self.tries();
        let tried = tries.entry(id.clone()).or_insert_with(|| Tries {
            selected: selected.clone(),
            missed: BTreeMap::new(),
            current: None,
        });
        let preferred = |key: &[u8; 32]| preferred.is_some_and(|keys| keys.contains(key));
        let proven = self.proven.borrow();
        let proved = proven.get(id).map(|server| &server.key);
        let routed = goes_over_a_route(selected);
        // Over a route a preferred key that missed leaves one try, for the first of
        // the others, so that the server can still be told.
        let another = routed && proved.is_none() && !tried.missed.is_empty();
        if another && !(tried.missed.len() == 1 && tried.missed.keys().all(preferred)) {
            return None;
        }
        let tries_of_a_key = if routed { 1 } else { TRIES_OF_A_KEY };
        let only = proved.or(tried.current.as_deref()).filter(|_| routed);
        let key = pins
            .into_iter()
            .filter(|key| only.is_none_or(|first| first == key))
            .filter_map(|key| {
                let digest = key_digest(&key);
                let misses = tried.missed.get(&digest).copied().unwrap_or(0);
                let rank = if another || preferred(&digest) {
                    0
                } else if Some(&key) == proved {
                    1
                } else {
                    2
                };
                (misses < tries_of_a_key).then_some((rank, key))
            })
            .min_by_key(|(rank, _)| *rank)?
            .1;
        if tried.current.as_deref() != Some(&key) {
            tried.current = Some(Arc::new(key));
        }
        tried.current.clone()
    }

    /// The server of `selected` answered on a connection held to `key`.
    pub(super) fn proved(&self, selected: &SelectedProfile, key: &PinnedKey) {
        let id = &selected.profile.id;
        let mut tries = self.tries();
        if let Some(tried) = tries.get_mut(id) {
            tried.current = None;
            if !tried.missed.is_empty() && !goes_over_a_route(selected) {
                tried.missed.remove(&key_digest(key));
            }
        }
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
    pub(super) fn did_not_prove(&self, selected: &SelectedProfile, attempt: Arc<PinnedKey>) {
        let id = &selected.profile.id;
        let mut tries = self.tries();
        let Some(tried) = tries.get_mut(id) else {
            return;
        };
        if tried
            .current
            .take_if(|key| Arc::ptr_eq(key, &attempt))
            .is_none()
        {
            return;
        }
        let digest = key_digest(&attempt);
        *tried.missed.entry(digest).or_default() += 1;
        let ended = self.proven.send_if_modified(|proven| {
            if proven.get(id).is_some_and(|server| server.key == *attempt) {
                proven.remove(id);
                return true;
            }
            false
        });
        // Other pins can identify the server again once this proof ends.
        if ended && !goes_over_a_route(selected) {
            tried.missed.retain(|key, _| *key == digest);
        }
    }

    fn tries(&self) -> MutexGuard<'_, BTreeMap<String, Tries>> {
        self.tries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::super::one_machine::tests::{both, home, server, FIRST, SECOND};
    use super::super::{DureBackendRouteV1, DureBackendTransportState};
    use super::*;
    use dure_backend_client::test_support::{ssh_selected, write_owner_file};
    use dure_backend_client::ProfileEndpoint;
    use serde_json::json;
    use std::path::Path;

    /// One request to the server, over a new connection or the kept one.
    pub(crate) async fn ask(state: &DureBackendTransportState, root: &Path) -> Result<(), String> {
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

    pub(crate) fn two_key_server(
        both_pinned: bool,
    ) -> (
        tempfile::TempDir,
        DureBackendTransportState,
        SelectedProfile,
    ) {
        let dir = home();
        let copy = if both_pinned {
            both()
        } else {
            "build.example.test ssh-rsa AAAAsecond\n".into()
        };
        // The fixture matches the key it holds with grep. Accept either.
        let state = server(dir.path(), "AAAA.*", &copy);
        let selected =
            dure_backend_client::selected_profile(dir.path(), &state.config, Some("remote"))
                .unwrap();
        (dir, state, selected)
    }

    fn prefer(state: &DureBackendTransportState, keys: &[PinnedKey]) {
        state.prefer_keys(BTreeMap::from([(
            "remote".into(),
            keys.iter().map(key_digest).collect(),
        )]));
    }

    #[tokio::test]
    async fn preferences_only_reorder_pins_and_keep_their_relative_order() {
        let (home, state, selected) = two_key_server(true);
        let keys = pinned_keys_of(&selected).unwrap();
        let loaded = state.loading_key_preferences();
        let first = state.proven.key_to_try(&selected);
        tokio::pin!(first);
        tokio::select! {
            biased;
            _ = &mut first => panic!("chose before preferences arrived"),
            () = tokio::task::yield_now() => (),
        }
        prefer(&state, &keys[1..]);
        loaded();
        assert_eq!(first.await.unwrap().as_ref(), &keys[1]);
        assert_eq!(proven(&state), None);
        prefer(&state, &keys);
        assert_eq!(
            state.proven.key_to_try(&selected).await.unwrap().as_ref(),
            &keys[0]
        );
        prefer(&state, &keys[1..]);
        ask(&state, home.path()).await.unwrap();
        assert_eq!(tried(home.path()), [SECOND]);
        assert_eq!(proven(&state).as_deref(), Some(SECOND));
        state.close().await;

        pin(home.path(), "build.example.test ssh-ed25519 AAAAfirst\n");
        ask(&state, home.path()).await.unwrap();
        assert_eq!(tried(home.path()), [FIRST]);
        assert_eq!(proven(&state).as_deref(), Some(FIRST));
        state.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_read_cannot_hold_up_the_first_connection() {
        let (_home, state, selected) = two_key_server(true);
        let loaded = state.loading_key_preferences();
        let start = tokio::time::Instant::now();
        let first = timeout(Duration::from_secs(3), state.proven.key_to_try(&selected))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(start.elapsed(), PREFERENCE_WAIT);
        assert_eq!(first.blob, FIRST);

        prefer(&state, &pinned_keys_of(&selected).unwrap()[1..]);
        loaded();
        assert_eq!(
            state.proven.key_to_try(&selected).await.unwrap().blob,
            SECOND
        );
    }

    #[tokio::test]
    async fn a_late_miss_cannot_undo_a_new_try_or_a_proof() {
        let (_home, state, selected) = two_key_server(true);
        let servers = &state.proven;
        let first = servers.key_to_try(&selected).await.unwrap();
        let late = servers.key_to_try(&selected).await.unwrap();
        servers.did_not_prove(&selected, first);
        let next = servers.key_to_try(&selected).await.unwrap();
        servers.did_not_prove(&selected, late);
        assert_eq!(
            servers.key_to_try(&selected).await.unwrap().as_ref(),
            next.as_ref()
        );
        servers.proved(&selected, &next);
        servers.did_not_prove(&selected, next);
        assert_eq!(proven(&state).as_deref(), Some(FIRST));
    }

    #[tokio::test]
    async fn a_route_tries_the_preference_and_then_one_other_key() {
        let home = home();
        let root = home.path();
        let state = behind_a_jump_host(root, FIRST);
        let selected =
            dure_backend_client::selected_profile(root, &state.config, Some("remote")).unwrap();
        prefer(&state, &pinned_keys_of(&selected).unwrap()[1..]);
        ask(&state, root).await.unwrap();
        assert_eq!(tried(root), [SECOND, FIRST, SECOND]);
        assert_eq!(logins(root), 2);
        assert_eq!(proven(&state), None);
        for _ in 0..2 {
            state.close().await;
            ask(&state, root).await.unwrap();
            assert_eq!(tried(root), [FIRST]);
            assert_eq!(logins(root), 1);
            assert_eq!(proven(&state).as_deref(), Some(FIRST));
            // What is proved stays so when nothing needs the other key any more.
            state.prefer_keys(BTreeMap::new());
        }
        state.close().await;
    }

    #[tokio::test]
    async fn a_route_tries_no_third_key_and_no_second_without_a_preference() {
        for preference in [0..0, 0..1, 1..2, 0..2] {
            let home = home();
            let state = behind_a_jump_host(home.path(), FIRST);
            let selected =
                dure_backend_client::selected_profile(home.path(), &state.config, Some("remote"))
                    .unwrap();
            let keys = pinned_keys_of(&selected).unwrap();
            prefer(&state, &keys[preference.clone()]);
            let tries = if preference.is_empty() { 1 } else { 2 };
            let mut used = BTreeSet::new();
            for _ in 0..tries {
                let key = state.proven.key_to_try(&selected).await.unwrap();
                assert!(used.insert(key.blob.clone()));
                state.proven.did_not_prove(&selected, key);
            }
            assert!(state.proven.key_to_try(&selected).await.is_none());
        }
    }

    #[tokio::test]
    async fn concurrent_misses_spend_one_try() {
        let home = home();
        let root = home.path();
        let state = server(root, SECOND, &both());
        // Neither single-key connection may finish before both have started.
        let ssh = root.join("ssh-fixture");
        let script = std::fs::read_to_string(&ssh).unwrap();
        let barrier = format!(
            "while [ \"$(wc -l < '{}')\" -lt 2 ]; do sleep 0.01; done\ngrep -q",
            root.join("tried").display()
        );
        crate::fixture_executable::write_fixture_executable(
            &ssh,
            script.replace("grep -q", &barrier),
        );
        let (left, right) = tokio::join!(ask(&state, root), ask(&state, root));
        left.unwrap();
        right.unwrap();
        assert_eq!(proven(&state), None);
        assert_eq!(tried(root).len(), 6);
        state.close().await;

        crate::fixture_executable::write_fixture_executable(&ssh, script.replace(SECOND, "AAAA.*"));
        ask(&state, root).await.unwrap();
        assert_eq!(tried(root), [FIRST]);
        assert_eq!(proven(&state).as_deref(), Some(FIRST));
        state.close().await;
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

    #[tokio::test]
    async fn losing_a_proof_gives_the_other_pins_fresh_tries() {
        let home = home();
        let root = home.path();
        let state = server(root, SECOND, &both());
        let selected =
            dure_backend_client::selected_profile(root, &state.config, Some("remote")).unwrap();
        let keys = pinned_keys_of(&selected).unwrap();
        for _ in 0..TRIES_OF_A_KEY {
            ask(&state, root).await.unwrap();
            assert_eq!(tried(root), [FIRST, FIRST, SECOND]);
            state.close().await;
        }
        ask(&state, root).await.unwrap();
        assert_eq!(tried(root), [SECOND]);
        assert_eq!(proven(&state).as_deref(), Some(SECOND));
        state.close().await;

        prefer(&state, &keys[..1]);
        assert_eq!(
            state.proven.key_to_try(&selected).await.unwrap().blob,
            SECOND
        );
        prefer(&state, &keys[1..]);
        let ssh = root.join("ssh-fixture");
        let script = std::fs::read_to_string(&ssh).unwrap();
        crate::fixture_executable::write_fixture_executable(&ssh, script.replace(SECOND, FIRST));
        for _ in 0..TRIES_OF_A_KEY {
            ask(&state, root).await.unwrap();
            assert_eq!(tried(root), [SECOND, FIRST, SECOND]);
            assert_eq!(proven(&state), None);
            state.close().await;
        }
        ask(&state, root).await.unwrap();
        assert_eq!(tried(root), [FIRST]);
        assert_eq!(proven(&state).as_deref(), Some(FIRST));
        state.close().await;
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

    /// The same server behind a jump host. Its `ssh` runs the route command as the
    /// real one does, and that writes down each login at the jump host.
    fn behind_a_jump_host(root: &Path, held: &str) -> DureBackendTransportState {
        let mut state = server(root, held, &both());
        let written = |name: &str, value: serde_json::Value| {
            write_owner_file(&root.join(name), value.to_string().as_bytes(), false);
        };
        written(
            "backend-ssh-references.json",
            json!({
                "schemaVersion": 1,
                "kind": "dure.backend_ssh_references",
                "references": [{
                    "reference": "known-hosts-profile:remote",
                    "kind": "known_hosts_file",
                    "path": root.join("known-hosts"),
                }],
            }),
        );
        written(
            "backend-ssh-routes.json",
            json!({
                "schemaVersion": 1,
                "kind": "dure.backend_ssh_routes",
                "routes": [{ "profileId": "remote", "sshConfigAlias": "build-box" }],
            }),
        );
        let hmux = root.join("hmux");
        let script = format!(
            "#!/bin/sh\n\
             [ \"$1\" = capabilities ] && exec echo '{{\"capabilities\":[\"ssh_route_stdio_v1\"]}}'\n\
             echo login >> '{}'\n",
            root.join("logins").display()
        );
        write_owner_file(&hmux, script.as_bytes(), true);
        let ssh = root.join("ssh-fixture");
        let over_it = "#!/bin/sh\nfor word in \"$@\"; do case \"$word\" in\n\
                       ProxyCommand=*) sh -c \"${word#ProxyCommand=}\" ;;\nesac; done\n";
        let script = std::fs::read_to_string(&ssh).unwrap();
        std::fs::remove_file(&ssh).unwrap();
        write_owner_file(&ssh, script.replacen("#!/bin/sh\n", over_it, 1).as_bytes(), true);
        state.config.ssh_reference_profile_override = None;
        state.config.known_hosts_override = None;
        state.config.route_command = Some(hmux);
        state
    }

    /// The logins at the jump host since the last look.
    fn logins(root: &Path) -> usize {
        let all = std::fs::read_to_string(root.join("logins")).unwrap_or_default();
        let _ = std::fs::remove_file(root.join("logins"));
        all.lines().count()
    }

    /// Each connection signs in at the jump host once, as it did before, also
    /// after it ended.
    #[tokio::test]
    async fn a_proof_behind_a_jump_host_costs_no_login_there() {
        let home = home();
        let state = behind_a_jump_host(home.path(), FIRST);
        for _ in 0..3 {
            ask(&state, home.path()).await.unwrap();
            assert_eq!(
                (logins(home.path()), tried(home.path())),
                (1, vec![FIRST.into()])
            );
            assert_eq!(proven(&state).as_deref(), Some(FIRST));
            state.close().await;
        }
    }

    /// A server there that doesn't hold the first pinned key costs one login more,
    /// once while the app runs, whatever becomes of its pins meanwhile.
    #[tokio::test]
    async fn a_key_that_missed_behind_a_jump_host_costs_one_login_and_no_more() {
        let home = home();
        let state = behind_a_jump_host(home.path(), SECOND);
        ask(&state, home.path()).await.unwrap();
        assert_eq!(logins(home.path()), 2);
        assert_eq!(tried(home.path()), [FIRST, FIRST, SECOND]);
        for _ in 0..2 * TRIES_OF_A_KEY {
            state.close().await;
            pin(home.path(), &both());
            ask(&state, home.path()).await.unwrap();
            assert_eq!(logins(home.path()), 1);
            assert_eq!(tried(home.path()), [FIRST, SECOND]);
            assert_eq!(proven(&state), None);
        }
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
        crate::fixture_executable::write_fixture_executable(&ssh, script.replace(FIRST, SECOND));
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
        crate::fixture_executable::write_fixture_executable(&ssh, script.replace(FIRST, "AAAAnobody"));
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
