//! A host of one team organization, written from the contract's text alone.
//!
//! It is here to be broken: [`Fault`] breaks one rule on purpose, so each
//! scenario is shown to notice the host it would let through. The real
//! backend, which the same scenarios run against (the control plane's
//! `tests/team_host.rs`), can't be told to do that.
//!
//! It keeps no history and checks no signature of the team contract: its
//! credentials are its own (an HMAC where `dk1` has an Ed25519 signature, over
//! the same facts), and its documents carry only the names a scenario reads.
//! What it does keep is the shape of every answer a scenario checks: the silent
//! cases of 3.4 and how they end, `open` with the use count, `revoked` with a
//! proof, the watch's `quiet` and ping deadline, `feature_missing`, and a
//! pre-auth pool that drops its oldest connection.

use crate::clocks::Clocks;
use crate::credential::{Credential, SessionFacts};
use crate::frames::{self, Frame};
use crate::host::{HostIdentity, Incoming, Paired, ScriptedHost, Session};
use crate::line::{Cutter, End};
use crate::scenarios::versions::CONTRACT_FEATURES;
use crate::under_test::{HostUnderTest, Member};
use dure_hub_client::HubAddress;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::team::{MAX_TEAM_REQUEST_BYTES, MAX_TEAM_SMALL_BYTES};
use ring::hmac;
use ring::rand::{SecureRandom as _, SystemRandom};
use rustls::ServerConfig;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What the host speaks (contract 10).
pub const FEATURES: [&str; 11] = [
    "conversations.read.v1",
    "conversations.manage.v1",
    "messages.post.v1",
    "threads.v1",
    "reactions.v1",
    "mentions.people.v1",
    "read_state.v1",
    "members.v1",
    "join.v1",
    "watch.v1",
    "signatures.v1",
];

/// How many connections that have not proved a key the host holds at once.
pub const PRE_AUTH_POOL: usize = 8;

/// One way the fake host breaks the contract. Each scenario names the rule a
/// fault breaks, and its tests show that the scenario sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// A member's credential is answered for a kind that is not a team kind.
    ServesExistingKinds,
    /// A kind that is not a team kind gets the host's silence, which a phone
    /// takes as its removal.
    SilencesExistingKinds,
    /// The silent cases end without `close_notify`, as the network could.
    CutsInsteadOfSilence,
    /// A captured credential is taken on another session.
    TakesReplayedCredential,
    /// A removal leaves the member's watch open.
    KeepsRemovedWatch,
    /// A full pool turns new connections away and keeps the ones it holds,
    /// as the hub's single count of eight does today.
    RefusesWhenFull,
    /// As [`Self::RefusesWhenFull`], and a connection that ended before its
    /// hello keeps its place.
    KeepsEndedInPool,
    /// A member's connection keeps its place in the pool after its hello,
    /// and goes as the oldest.
    PoolCountsMembers,
    /// A watch on which nothing happens gets no `quiet`.
    NeverQuiet,
    /// A watch whose client never pings is kept.
    KeepsSilentWatch,
    /// A watch whose client never pings is ended in half the time it has.
    HurriesSilentWatch,
    /// A request is served whatever it `requires`.
    IgnoresRequires,
    /// The hello lists only what an older contract had: none of the
    /// features an app shows nothing without.
    OlderContract,
}

pub struct FakeHost {
    shared: Arc<Shared>,
    team_address: HubAddress,
    /// `None` once downgraded.
    team: Mutex<Option<ScriptedHost>>,
    phone: ScriptedHost,
    owner: Member,
}

struct Shared {
    organization_id: String,
    fingerprint: String,
    clocks: Clocks,
    fault: Fault,
    tls: Arc<ServerConfig>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    devices: HashMap<String, Row>,
    /// The membership log's length.
    log: u64,
    /// Connections that have not proved a key yet, oldest first.
    pool: VecDeque<(u64, Cutter)>,
    admitted: u64,
}

struct Row {
    key: hmac::Key,
    uses: u64,
    /// The proof a removed device is answered with.
    removed: Option<Value>,
    /// Which of the device's watches is the newest: a new one ends the older.
    watch: u64,
}

impl FakeHost {
    /// A host with one organization and its owner, registered at
    /// `relay_endpoint` on a team id and a phone id under one certificate.
    ///
    /// # Errors
    /// When the relay can't be reached.
    pub fn start(relay_endpoint: &str, clocks: Clocks, fault: Fault) -> io::Result<Self> {
        let identity = HostIdentity::generate();
        let shared = Arc::new(Shared {
            organization_id: format!("org-qa-{}", random_hex(4)),
            fingerprint: identity.fingerprint(),
            clocks,
            fault,
            // TLS 1.2 too, as the hub serves its phones: a team hello over it
            // has to get the host's silence.
            tls: identity.serving(&[&rustls::version::TLS13, &rustls::version::TLS12]),
            state: Mutex::new(State::default()),
        });
        let team = {
            let shared = Arc::clone(&shared);
            let id = format!("team-{}", random_hex(8));
            ScriptedHost::start(relay_endpoint, &id, &identity, move |incoming| {
                shared.serve_team(incoming);
            })?
        };
        let phone = {
            let shared = Arc::clone(&shared);
            let id = format!("phone-{}", random_hex(8));
            ScriptedHost::start(relay_endpoint, &id, &identity, move |incoming| {
                shared.serve_phone(incoming);
            })?
        };
        let owner = shared.admit();
        Ok(Self {
            shared,
            team_address: team.address().clone(),
            team: Mutex::new(Some(team)),
            phone,
            owner,
        })
    }
}

impl HostUnderTest for FakeHost {
    fn team_address(&self) -> &HubAddress {
        &self.team_address
    }

    fn phone_address(&self) -> &HubAddress {
        self.phone.address()
    }

    fn organization_id(&self) -> &str {
        &self.shared.organization_id
    }

    fn clocks(&self) -> Clocks {
        self.shared.clocks
    }

    fn owner(&self) -> Member {
        self.owner.clone()
    }

    fn admit(&self) -> Member {
        self.shared.admit()
    }

    fn remove(&self, member: &Member) {
        let mut state = self.shared.state();
        state.log += 1;
        let proof = json!({ "seq": state.log, "removes": member.device_id() });
        if let Some(row) = state.devices.get_mut(member.device_id()) {
            row.removed = Some(proof);
        }
    }

    fn downgrade(&self) {
        self.team
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

/// The fake's own credential: `dk1.<device id>.<HMAC-SHA512 in hex>` over
/// what contract 3.2 signs, so it has the real token's shape and is bound to
/// the session as the real one is.
pub struct FakeCredential {
    device_id: String,
    key: hmac::Key,
}

impl Credential for FakeCredential {
    fn device_id(&self) -> &str {
        &self.device_id
    }

    fn token(&self, facts: &SessionFacts) -> String {
        format!(
            "dk1.{}.{}",
            self.device_id,
            hex(hmac::sign(&self.key, &signed_input(&self.device_id, facts)).as_ref())
        )
    }
}

fn signed_input(device_id: &str, facts: &SessionFacts) -> Vec<u8> {
    let mut input = Vec::new();
    for field in [
        b"dure-team-dk1:1".as_slice(),
        device_id.as_bytes(),
        facts.organization_id.as_bytes(),
        facts.host_fingerprint.as_bytes(),
        &facts.exporter,
    ] {
        input.extend_from_slice(&u32::try_from(field.len()).expect("short").to_be_bytes());
        input.extend_from_slice(field);
    }
    input
}

/// How a hello is answered.
enum Verdict {
    /// Nothing at all: one of the silent cases of 3.4.
    Silence,
    /// Nothing, and no word of the host's either: it judged nobody.
    NotJudged,
    /// A device that proved its key.
    Member { device_id: String, uses: u64 },
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn admit(&self) -> Member {
        let mut secret = [0; 32];
        SystemRandom::new().fill(&mut secret).expect("random bytes");
        let device_id = format!("mdev-{}", random_hex(6));
        let mut state = self.state();
        state.log += 1;
        state.devices.insert(
            device_id.clone(),
            Row {
                key: hmac::Key::new(hmac::HMAC_SHA512, &secret),
                uses: 0,
                removed: None,
                watch: 0,
            },
        );
        Member {
            credential: Arc::new(FakeCredential {
                device_id,
                key: hmac::Key::new(hmac::HMAC_SHA512, &secret),
            }),
        }
    }

    /// The phone hub's id: it serves paired phones, and a team credential
    /// gets nothing there. This fake has no phones.
    fn serve_phone(&self, incoming: Incoming) {
        let Ok(mut session) = incoming
            .pair()
            .and_then(|paired| paired.tls(Arc::clone(&self.tls), self.clocks.frame))
        else {
            return;
        };
        let _ = session.read_hello(self.clocks.pre_auth);
        self.say_nothing(session);
    }

    fn serve_team(&self, incoming: Incoming) {
        let Ok(paired) = incoming.pair() else {
            return;
        };
        let Some(ticket) = self.enter_pool(&paired) else {
            return;
        };
        let session = paired.tls(Arc::clone(&self.tls), self.clocks.frame);
        let Ok(mut session) = session else {
            self.leave_pool(ticket);
            return;
        };
        let hello = session.read_hello(self.clocks.pre_auth);
        let Ok(hello) = hello else {
            if self.fault != Fault::KeepsEndedInPool {
                self.leave_pool(ticket);
            }
            return session.cut();
        };
        if self.fault != Fault::PoolCountsMembers {
            self.leave_pool(ticket);
        }
        let (device_id, uses) = match self.verify(&session, &hello.token, &hello.request) {
            Verdict::Silence => return self.say_nothing(session),
            Verdict::NotJudged => return session.cut(),
            Verdict::Member { device_id, uses } => (device_id, uses),
        };
        if session.ack(&device_id).is_err() {
            return;
        }
        let removed = self.state().devices[&device_id].removed.clone();
        if let Some(proof) = removed {
            return self.finish(
                session,
                &frames::refused("revoked", Some(json!({ "proof": proof }))),
            );
        }
        let open = frames::open(uses);
        if session
            .line()
            .write(&open.bytes, MAX_TEAM_SMALL_BYTES)
            .is_err()
        {
            return;
        }
        match hello.request {
            HubRequest::TeamQueryV1 { .. } => self.answer_query(session, &device_id),
            HubRequest::TeamWatchV1 { .. } => self.watch(session, &device_id),
            // No scenario here sends a command, and the fake carries none.
            HubRequest::TeamCommandV1 { .. } => {
                self.finish(session, &frames::refused("unsupported", None));
            }
            // Served only under `Fault::ServesExistingKinds`: `verify` judges
            // no other kind.
            _ => self.finish(
                session,
                &Frame::of(json!({ "frame": "answer", "document": {} })),
            ),
        }
    }

    /// Who the hello proves, or the host's silence (3.4).
    fn verify(&self, session: &Session, token: &str, request: &HubRequest) -> Verdict {
        let organization_id = match request {
            HubRequest::TeamQueryV1 { organization_id }
            | HubRequest::TeamCommandV1 {
                organization_id, ..
            }
            | HubRequest::TeamWatchV1 { organization_id } => organization_id.clone(),
            // A phone's kinds, whoever asks. The phones pin the same
            // certificate, so it may be one that a relay brought here.
            _ if self.fault == Fault::ServesExistingKinds => self.organization_id.clone(),
            _ if self.fault == Fault::SilencesExistingKinds => return Verdict::Silence,
            _ => return Verdict::NotJudged,
        };
        let Some(exporter) = session.exporter() else {
            return Verdict::Silence;
        };
        let Some((device_id, _)) = split_dk1(token) else {
            return Verdict::Silence;
        };
        if organization_id != self.organization_id {
            return Verdict::Silence;
        }
        let facts = SessionFacts {
            exporter,
            organization_id,
            host_fingerprint: self.fingerprint.clone(),
        };
        let mut state = self.state();
        let Some(row) = state.devices.get_mut(device_id) else {
            return Verdict::Silence;
        };
        let taken = self.fault == Fault::TakesReplayedCredential && token.starts_with("dk1.");
        let expected = format!(
            "dk1.{device_id}.{}",
            hex(hmac::sign(&row.key, &signed_input(device_id, &facts)).as_ref())
        );
        if !taken && expected != token {
            return Verdict::Silence;
        }
        row.uses += 1;
        Verdict::Member {
            device_id: device_id.to_string(),
            uses: row.uses,
        }
    }

    fn answer_query(&self, mut session: Session, device_id: &str) {
        let Ok(bytes) = session
            .line()
            .read(MAX_TEAM_REQUEST_BYTES, self.clocks.frame)
        else {
            return;
        };
        let query = Frame::read(bytes);
        if let Some(missing) = self.missing(&query) {
            return self.finish(session, &missing);
        }
        let answer = if query.value.pointer("/document/read") == Some(&json!("hello")) {
            let log = self.state().log;
            json!({ "answer": "hello", "with": {
                "organization": { "id": self.organization_id, "name": "QA" },
                "you": { "device": device_id, "standing": "active" },
                "log": log,
                "features": self.features(),
            } })
        } else {
            json!({ "answer": query.value.pointer("/document/read") })
        };
        self.finish(
            session,
            &Frame::of(json!({ "frame": "answer", "document": answer })),
        );
    }

    /// The watch of 9.3: a first frame with a gap, `quiet` when nothing was
    /// written for a while, an end when the client stopped pinging, and
    /// `revoked` when its member is removed.
    fn watch(&self, mut session: Session, device_id: &str) {
        let clocks = self.clocks;
        let Ok(bytes) = session.line().read(MAX_TEAM_SMALL_BYTES, clocks.frame) else {
            return;
        };
        if let Some(missing) = self.missing(&Frame::read(bytes)) {
            return self.finish(session, &missing);
        }
        let generation = {
            let mut state = self.state();
            let row = state.devices.get_mut(device_id).expect("a verified device");
            row.watch += 1;
            row.watch
        };
        let first = json!({ "frame": "watched", "document": {
            "gap": true, "events": [], "cursor": self.cursor(), "more": false } });
        if session
            .line()
            .write(&Frame::of(first).bytes, MAX_TEAM_SMALL_BYTES)
            .is_err()
        {
            return;
        }
        let tick = (clocks.quiet.min(clocks.ping) / 4).max(Duration::from_millis(5));
        let (mut wrote, mut heard) = (Instant::now(), Instant::now());
        loop {
            let (removed, superseded) = {
                let state = self.state();
                let row = &state.devices[device_id];
                (row.removed.clone(), row.watch != generation)
            };
            if let Some(proof) = removed.filter(|_| self.fault != Fault::KeepsRemovedWatch) {
                let revoked = frames::refused("revoked", Some(json!({ "proof": proof })));
                return self.finish(session, &revoked);
            }
            if superseded {
                return session.close();
            }
            let allowed = match self.fault {
                Fault::HurriesSilentWatch => clocks.ping_timeout / 2,
                _ => clocks.ping_timeout,
            };
            if heard.elapsed() >= allowed && self.fault != Fault::KeepsSilentWatch {
                return session.close();
            }
            if wrote.elapsed() >= clocks.quiet && self.fault != Fault::NeverQuiet {
                let quiet = frames::quiet(&self.cursor());
                if session
                    .line()
                    .write(&quiet.bytes, MAX_TEAM_SMALL_BYTES)
                    .is_err()
                {
                    return;
                }
                wrote = Instant::now();
            }
            match session.line().poll(MAX_TEAM_SMALL_BYTES, tick) {
                Ok(Some(_)) => heard = Instant::now(),
                Ok(None) => {}
                Err(End::Closed | End::Lost(_) | End::Broken(_) | End::TimedOut) => return,
            }
        }
    }

    /// What the hello lists.
    fn features(&self) -> Vec<&'static str> {
        let older = |feature: &&str| {
            self.fault != Fault::OlderContract || !CONTRACT_FEATURES.contains(feature)
        };
        FEATURES.into_iter().filter(older).collect()
    }

    /// The `feature_missing` refusal for the first feature `request`
    /// requires and the host does not speak.
    fn missing(&self, request: &Frame) -> Option<Frame> {
        if self.fault == Fault::IgnoresRequires {
            return None;
        }
        let requires = request.value.get("requires")?.as_array()?;
        let feature = requires
            .iter()
            .filter_map(Value::as_str)
            .find(|feature| !FEATURES.contains(feature))?;
        Some(frames::refused(
            "feature_missing",
            Some(json!({ "feature": feature })),
        ))
    }

    /// The cursor of 9.3: only the host reads it, and it always has the
    /// same length.
    fn cursor(&self) -> String {
        random_hex(32)
    }

    /// Write `last` and end the session.
    fn finish(&self, mut session: Session, last: &Frame) {
        if session
            .line()
            .write(&last.bytes, MAX_TEAM_REQUEST_BYTES)
            .is_ok()
        {
            session.close();
        }
    }

    fn say_nothing(&self, session: Session) {
        if self.fault == Fault::CutsInsteadOfSilence {
            session.cut();
        } else {
            session.close();
        }
    }

    /// Count a connection that has proved nothing yet. When the pool is
    /// full, the oldest one in it is dropped (the amendment's H4); `None`
    /// when this one is turned away instead.
    fn enter_pool(&self, paired: &Paired) -> Option<u64> {
        let cutter = paired.cutter().ok()?;
        let refuses_new = matches!(self.fault, Fault::RefusesWhenFull | Fault::KeepsEndedInPool);
        let mut state = self.state();
        if refuses_new && state.pool.len() >= PRE_AUTH_POOL {
            cutter.cut();
            return None;
        }
        state.admitted += 1;
        let ticket = state.admitted;
        state.pool.push_back((ticket, cutter));
        while state.pool.len() > PRE_AUTH_POOL {
            if let Some((_, oldest)) = state.pool.pop_front() {
                oldest.cut();
            }
        }
        Some(ticket)
    }

    fn leave_pool(&self, ticket: u64) {
        self.state().pool.retain(|(held, _)| *held != ticket);
    }
}

/// The device id and the signature of a `dk1` token (contract 3.2), or
/// `None` when it is not one.
fn split_dk1(token: &str) -> Option<(&str, &str)> {
    let rest = token.strip_prefix("dk1.")?;
    let split = rest.len().checked_sub(129)?;
    let (device_id, signature) = rest.split_at(split);
    let signature = signature.strip_prefix('.')?;
    let well_formed = !device_id.is_empty()
        && signature
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    well_formed.then_some((device_id, signature))
}

fn random_hex(bytes: usize) -> String {
    let mut random = vec![0; bytes];
    SystemRandom::new().fill(&mut random).expect("random bytes");
    hex(&random)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dk1_token_splits_on_its_last_129_characters() {
        let signature = "ab".repeat(64);
        let token = format!("dk1.mdev.with.dots.{signature}");
        assert_eq!(
            split_dk1(&token),
            Some(("mdev.with.dots", signature.as_str()))
        );
        for refused in [
            "dk1.".to_string(),
            format!("dk1..{signature}"),
            format!("dk1.mdev.{}", "AB".repeat(64)),
            format!("dk1.mdev-{signature}"),
            format!("inv1.mdev.{signature}"),
        ] {
            assert_eq!(split_dk1(&refused), None, "{refused}");
        }
    }

    #[test]
    fn a_fake_credential_is_bound_to_its_session() {
        let key = hmac::Key::new(hmac::HMAC_SHA512, b"secret");
        let credential = FakeCredential {
            device_id: "mdev-1".to_string(),
            key,
        };
        let facts = |exporter| SessionFacts {
            exporter,
            organization_id: "org-1".to_string(),
            host_fingerprint: "SHA256:x".to_string(),
        };
        let token = credential.token(&facts([1; 32]));
        assert_eq!(split_dk1(&token).map(|(id, _)| id), Some("mdev-1"));
        assert_ne!(token, credential.token(&facts([2; 32])));
    }
}
