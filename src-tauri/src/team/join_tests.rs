use std::sync::{Arc, Mutex};

use dure_team::frame::ToHost;
use dure_team::host::{Answer, Answered as HostAnswer, Challenge, Greeting, Query, Route, You};
use dure_team::id::{ResourceId, RoleName};
use dure_team::identity::{Departed, Invitation, Member as Certified, MemberDevice};
use dure_team::names::role;
use serde_json::json;

use super::super::join_record::AnsweredJoin;
use super::super::keys::test_key;
use super::super::keystore::test_file_store;
use super::super::record::tests::stopping_at;
use super::super::test_host::{
    answered, frame, lost, opens, page, principal, refused, revoked, unreachable, Organization,
    Step, TestHost, OWNER, PIN_DIGEST, THEO,
};
use super::*;

const INVITE: u8 = 50;
const NOW: u64 = 1_000;

/// Zoe's app, which holds no record yet.
struct Zoe {
    _home: tempfile::TempDir,
    organizations: Organizations,
    host: TestHost,
    client: DeviceClient,
}

fn zoe() -> Zoe {
    let (home, keystore) = test_file_store();
    let organizations = Organizations::new(home.path(), keystore);
    let host = TestHost::new(&organizations, []);
    let client = DeviceClient::with_calls(organizations.clone(), Box::new(host.clone()));
    Zoe {
        _home: home,
        organizations,
        host,
        client,
    }
}

/// Ada's invite to Harbor, as its link says.
fn link(organization: &Organization) -> String {
    link_for(organization, "inv-1", INVITE)
}

/// Another invite of Ada's to Harbor, with its own key.
fn link_for(organization: &Organization, invite: &str, seed: u8) -> String {
    let joined = organization.member.kept.joined();
    let link = InviteLink {
        relay: joined.host.relay_endpoint.clone(),
        server_id: joined.host.server_id.clone(),
        host_fingerprint: joined.host.fingerprint.clone(),
        organization_id: joined.organization.clone(),
        invite_id: InviteId::new(invite).unwrap(),
        invite_key: InviteSeed::new([seed; 32]),
        root_key: joined.root_key,
        expires_at_ms: NOW + 60_000,
        organization_name: "Harbor".into(),
        inviter_name: "Ada".into(),
    };
    wrapping::wrap(&link.written())
}

/// The invite, as whoever made it signed it.
fn invitation(organization: &Organization, by: &str, keys: &OrganizationKeys) -> Vec<u8> {
    invitation_for(organization, by, keys, INVITE)
}

fn invitation_for(
    organization: &Organization,
    by: &str,
    keys: &OrganizationKeys,
    seed: u8,
) -> Vec<u8> {
    let invite = Invitation {
        by: principal(by),
        key: test_key(seed),
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: Vec::<ResourceId>::new(),
        expires_at_ms: NOW + 60_000,
    };
    let invite = Signed::sign(invite, organization.id(), keys, keys.person()).unwrap();
    let challenge = HostFrame::Challenge(Box::new(Challenge {
        principal: principal("prn-zoe"),
        device: DeviceId::new("mdev-zoe").unwrap(),
        // Ada's own certificate: she founded Harbor.
        owners: vec![organization.log[0].clone()],
        invite,
    }));
    serde_json::to_vec(&challenge).unwrap()
}

fn challenge(organization: &Organization) -> Vec<u8> {
    invitation(organization, OWNER, &organization.owner.1)
}

/// The three frames, as a host runs them: what it was sent, and what the
/// join's record said as each went out.
#[derive(Default)]
struct Script {
    opens: bool,
    challenge: Option<Result<Vec<u8>, HubClientError>>,
    joined: Option<Result<Vec<u8>, HubClientError>>,
    token: Option<String>,
    written: Vec<(Vec<u8>, Vec<Stage>)>,
    /// The join as it was kept when the host was dialed.
    made: Option<JoiningRecord>,
    /// Ends the join as frame 1 goes out, as a background look that stalled
    /// would.
    end_at_commit: bool,
}

#[derive(Clone)]
struct Frames {
    script: Arc<Mutex<Script>>,
    organizations: Organizations,
}

impl Frames {
    fn new(zoe: &Zoe, script: Script) -> Self {
        Self {
            script: Arc::new(Mutex::new(script)),
            organizations: zoe.organizations.clone(),
        }
    }

    fn stages(&self) -> Vec<Stage> {
        let joinings = self.organizations.joinings().unwrap();
        joinings
            .iter()
            .map(|record| record.joining().stage.clone())
            .collect()
    }

    fn written(&self) -> Vec<(Vec<u8>, Vec<Stage>)> {
        std::mem::take(&mut self.script.lock().unwrap().written)
    }
}

impl JoinCalls for Frames {
    fn open(&self, _: &TeamHost, sign: Signer<'_>) -> Result<Box<dyn Committing>, HubClientError> {
        let mut script = self.script.lock().unwrap();
        if !script.opens {
            return Err(HubClientError::Unreachable("no route".into()));
        }
        script.token = sign(&[3; 32]).ok();
        script.made = self.organizations.joinings().unwrap().into_iter().next();
        drop(script);
        Ok(Box::new(self.clone()))
    }
}

impl Committing for Frames {
    fn commit(
        self: Box<Self>,
        commit: &[u8],
    ) -> Result<(Vec<u8>, Box<dyn Requesting>), HubClientError> {
        let stages = self.stages();
        let mut script = self.script.lock().unwrap();
        script.written.push((commit.to_vec(), stages));
        if script.end_at_commit {
            let made = script.made.as_ref().expect("a join");
            self.organizations
                .end_joining(made.id(), "join.silent", |_| true, |_| {})
                .unwrap();
        }
        let challenge = script.challenge.take().expect("a challenge")?;
        drop(script);
        Ok((challenge, self))
    }
}

impl Requesting for Frames {
    fn request(self: Box<Self>, request: &[u8]) -> Result<Vec<u8>, HubClientError> {
        let stages = self.stages();
        let mut script = self.script.lock().unwrap();
        script.written.push((request.to_vec(), stages));
        script.joined.take().expect("joined")
    }
}

fn joined_as(handle: &str) -> Vec<u8> {
    frame(json!({ "frame": "joined", "handle": handle }))
}

/// A join that the host took, named and waiting.
fn waiting_join(organization: &Organization, zoe: &Zoe, state: &JoinState) -> JoiningRecord {
    let frames = Frames::new(
        zoe,
        Script {
            opens: true,
            challenge: Some(Ok(challenge(organization))),
            joined: Some(Ok(joined_as("zoe"))),
            ..Script::default()
        },
    );
    let link = link(organization);
    start(&zoe.client, &frames, state, &link, "Zoe", NOW).unwrap()
}

fn again(zoe: &Zoe, record: &JoiningRecord) -> JoiningRecord {
    zoe.organizations.find_joining(record.id()).unwrap()
}

/// Whether the keys made for the join still sign.
fn keys_sign(zoe: &Zoe, joining: &Joining) -> bool {
    let keys = joining.keys(&zoe.organizations).unwrap();
    let session = Session {
        organization: joining.organization.clone(),
        host: HostFingerprint::new(PIN_DIGEST),
        exported: [1; 32],
    };
    let input = Opener::Invite(joining.invite.clone()).signing_input(&session);
    keys.sign(&joining.person_key, &input).is_ok()
}

#[test]
fn a_join_spends_its_link_before_frame_one_and_keeps_its_ids_before_frame_three() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let frames = Frames::new(
        &zoe,
        Script {
            opens: true,
            challenge: Some(Ok(challenge(&organization))),
            joined: Some(Ok(joined_as("zoe"))),
            ..Script::default()
        },
    );
    let link = link(&organization);
    let record = start(&zoe.client, &frames, &state, &link, "Zoe", NOW).unwrap();
    let joining = record.joining();

    let token = frames.script.lock().unwrap().token.clone().unwrap();
    assert!(token.starts_with("inv1.inv-1."), "{token}");
    let [(commit, at_commit), (request, at_request)] =
        <[_; 2]>::try_from(frames.written()).unwrap();
    // Frame 1 went out once the link was spent, and fixes this app's keys.
    assert_eq!(at_commit, [Stage::Spent]);
    let JoinerFrame::Commit { commitment } = serde_json::from_slice(&commit).unwrap() else {
        panic!("a commit");
    };
    assert_eq!(commitment, joining.joiner_keys().commitment());
    // Frame 3 went out once the ids of frame 2 were kept, and is signed over
    // them: by the invite's key, and the device by this person's own.
    let [Stage::Named { named }] = at_request.as_slice() else {
        panic!("{at_request:?}");
    };
    assert_eq!(named.principal.as_str(), "prn-zoe");
    assert_eq!(named.inviter.principal.as_str(), OWNER);
    let JoinerFrame::Request(sent) = serde_json::from_slice(&request).unwrap() else {
        panic!("a request");
    };
    let invite = InviteKeys::of(&InviteSeed::new([INVITE; 32])).unwrap();
    let joiner = joining.joiner(named).unwrap();
    let asked = Signed {
        statement: joiner.clone(),
        signature: sent.join_request,
    };
    let device = Signed {
        statement: joiner.device(),
        signature: sent.device_certificate,
    };
    assert!(asked.holds_with(&device, organization.id(), &test_key(INVITE), &invite));
    assert_eq!(sent.joiner.display_name, "Zoe");

    let Stage::Named { named } = &joining.stage else {
        panic!("{:?}", joining.stage);
    };
    assert_eq!(named.handle.as_ref().map(Handle::as_str), Some("zoe"));
    assert_eq!(joining.organization_name, "Harbor");
    // The link runs one join.
    let refused = read_link(&zoe.organizations, &link, NOW).unwrap_err();
    assert_eq!(refused, LinkRefused::Spent);
    let started = start(&zoe.client, &frames, &state, &link, "Zoe", NOW);
    assert!(matches!(started, Err(Stopped::App("link.spent"))));
}

#[test]
fn a_failure_before_frame_one_leaves_the_link_to_be_tried_again() {
    let organization = Organization::new();
    let zoe = zoe();
    let frames = Frames::new(&zoe, Script::default());
    let link = link(&organization);
    let state = JoinState::default();
    let started = start(&zoe.client, &frames, &state, &link, "Zoe", NOW);
    assert!(matches!(started, Err(Stopped::Client(_))));
    assert!(frames.written().is_empty());
    assert!(zoe.organizations.joinings().unwrap().is_empty());
    assert!(read_link(&zoe.organizations, &link, NOW).is_ok());
}

#[test]
fn a_challenge_that_does_not_lead_to_the_inviter_ends_the_join_and_its_keys() {
    let organization = Organization::new();
    let zoe = zoe();
    // Signed by Theo, who is no owner, as if Ada had made it: what a host
    // that holds the seed could show.
    let forged = invitation(&organization, OWNER, &organization.member.keys);
    let frames = Frames::new(
        &zoe,
        Script {
            opens: true,
            challenge: Some(Ok(forged)),
            ..Script::default()
        },
    );
    let state = JoinState::default();
    let started = start(
        &zoe.client,
        &frames,
        &state,
        &link(&organization),
        "Zoe",
        NOW,
    );
    assert!(matches!(started, Err(Stopped::App("join.mismatch"))));
    // Nothing was shown to the host: frame 3 never went.
    assert_eq!(frames.written().len(), 1);
    let [record] = <[_; 1]>::try_from(zoe.organizations.joinings().unwrap()).unwrap();
    let joining = record.joining();
    assert_eq!(
        joining.stage,
        Stage::Ended {
            reason: "join.mismatch".into()
        }
    );
    assert!(!keys_sign(&zoe, joining));
}

/// The inviter's answer over `joining`, with `random`: what Ada's app
/// signs.
fn answer_of(organization: &Organization, joining: &Joining, random: Random) -> JoinAnswer {
    let named = joining.named().unwrap();
    let joiner = joining.joiner(named).unwrap();
    let commitment = joining.joiner_keys().commitment();
    let committed = CommittedJoin {
        invite_key: &joining.invite_key,
        commitment: &commitment,
        joiner: &joiner,
    };
    let owner = &organization.owner.1;
    let device = MemberDevice {
        principal: principal(OWNER),
        device: DeviceId::new("mdev-ada").unwrap(),
        device_key: *owner.device(),
        device_kind: DeviceKind::new("desktop").unwrap(),
        keystore_class: owner.class(),
    };
    let device = Signed::sign(device, organization.id(), owner, owner.person()).unwrap();
    JoinAnswer::sign(&committed, random, device, organization.id(), owner).unwrap()
}

fn hello(
    organization: &Organization,
    standing: Standing,
    answer: Option<JoinAnswer>,
    certificate: Option<LogEntry>,
) -> Value {
    hello_via(
        organization,
        standing,
        answer,
        certificate,
        "relay.example:443",
    )
}

/// A hello whose host states `relay` as its route.
fn hello_via(
    organization: &Organization,
    standing: Standing,
    answer: Option<JoinAnswer>,
    certificate: Option<LogEntry>,
    relay: &str,
) -> Value {
    answered(Answer::Hello(Box::new(Hello {
        organization: Greeting {
            id: organization.id().clone(),
            name: "Harbor".into(),
            frozen: false,
            freeze: None,
        },
        host: Route {
            server_id: "server-1".into(),
            relay: relay.into(),
        },
        you: You {
            principal: principal("prn-zoe"),
            device: DeviceId::new("mdev-zoe").unwrap(),
            standing,
        },
        join: answer.map(|answer| HostAnswer { answer }),
        certificate,
        log: organization.log.len() as u64,
        features: vec!["join.v1".into()],
    })))
}

fn done() -> Value {
    json!({ "frame": "reply", "document": { "reply": "done" } })
}

/// The command the host was sent last.
fn sent_command(host: &TestHost) -> Command {
    let seen = host.seen();
    let last = seen.last().expect("a call");
    match serde_json::from_slice(&last.frames[0]).unwrap() {
        ToHost::Command { document, .. } => document,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_first_answer_that_holds_is_kept_revealed_and_gives_both_apps_one_code() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let owner_random = Random::new([4; 32]);
    let good = answer_of(&organization, record.joining(), owner_random);
    // One over another commitment, which a host could have swapped in.
    let mut other = record.joining().clone();
    other.random = Random::new([8; 32]);
    let swapped = answer_of(&organization, &other, Random::new([5; 32]));
    zoe.host.then(opens(
        1,
        hello(&organization, Standing::Pending, Some(swapped), None),
    ));
    let id = record.id();
    assert!(matches!(
        step(&zoe.client, &state, id, NOW),
        Ok(Stepped::Waiting(_))
    ));
    assert!(again(&zoe, &record).joining().named().is_some());
    assert!(again(&zoe, &record).joining().code().is_none());

    zoe.host.then(opens(
        2,
        hello(&organization, Standing::Pending, Some(good.clone()), None),
    ));
    zoe.host.then(opens(3, done()));
    assert!(matches!(
        step(&zoe.client, &state, id, NOW),
        Ok(Stepped::Waiting(_))
    ));
    let record = again(&zoe, &record);
    let joining = record.joining();
    let Stage::Answered {
        answer, revealed, ..
    } = &joining.stage
    else {
        panic!("{:?}", joining.stage);
    };
    assert_eq!(**answer, good);
    assert!(*revealed);
    let Command::RevealJoin { random } = sent_command(&zoe.host) else {
        panic!("a reveal");
    };
    assert_eq!(random, joining.random);
    // Ada's app, from what it pinned and kept, comes to the same six digits.
    let named = joining.named().unwrap();
    let owners = AnsweredJoin::answered(
        test_key(INVITE),
        RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        joining.joiner_keys().commitment(),
        joining.joiner(named).unwrap(),
        owner_random,
    );
    let theirs = owners
        .code(
            random,
            &HostFingerprint::new(PIN_DIGEST),
            organization.id(),
            &joining.root_key,
        )
        .unwrap();
    assert_eq!(joining.code().unwrap(), theirs);
    // A later answer changes nothing.
    let later = answer_of(&organization, joining, Random::new([6; 32]));
    zoe.host.then(opens(
        4,
        hello(&organization, Standing::Pending, Some(later), None),
    ));
    step(&zoe.client, &state, id, NOW).unwrap();
    assert_eq!(again(&zoe, &record).joining().code().unwrap(), theirs);
}

#[test]
fn a_refusal_or_three_silences_end_a_waiting_join_and_drop_its_keys() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let turned_away = json!({ "frame": "refused", "document": { "refused": "join_refused" } });
    zoe.host.then(refused(1, turned_away));
    assert!(matches!(
        step(&zoe.client, &state, record.id(), NOW),
        Ok(Stepped::Done)
    ));
    let ended = again(&zoe, &record);
    assert_eq!(
        ended.joining().stage,
        Stage::Ended {
            reason: "join_refused".into()
        }
    );
    assert!(!keys_sign(&zoe, ended.joining()));

    // A connection lost on the way, or a relay that can't be reached, is
    // no silence of the host's (9.4): it ends nothing.
    let other = Organization::new();
    let zoe = self::zoe();
    let record = waiting_join(&other, &zoe, &state);
    for _ in 0..4 {
        zoe.host.then(unreachable());
        zoe.host.then(lost());
    }
    for _ in 0..8 {
        let stepped = step(&zoe.client, &state, record.id(), NOW).unwrap();
        assert!(matches!(stepped, Stepped::Waiting(_)));
    }
    assert!(keys_sign(&zoe, again(&zoe, &record).joining()));
    // The host closing in order three times in a row is.
    for silence in 1..=3 {
        zoe.host.then(silent());
        let stepped = step(&zoe.client, &state, record.id(), NOW).unwrap();
        assert_eq!(matches!(stepped, Stepped::Done), silence == 3, "{silence}");
    }
    let ended = again(&zoe, &record);
    assert_eq!(
        ended.joining().stage,
        Stage::Ended {
            reason: "join.silent".into()
        }
    );
    assert!(!keys_sign(&zoe, ended.joining()));
}

/// What the host was asked for the log, by where it began.
fn asked_after(host: &TestHost) -> Vec<u64> {
    host.seen()
        .iter()
        .filter_map(|seen| match serde_json::from_slice(&seen.frames[0]).ok()? {
            ToHost::Query {
                document: Query::Members { after, .. },
                ..
            } => Some(after),
            _ => None,
        })
        .collect()
}

#[test]
fn a_join_is_joined_only_with_its_certificate_in_the_followed_log_and_the_match_said() {
    let mut organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let id = record.id().to_owned();
    let answer = answer_of(&organization, record.joining(), Random::new([4; 32]));
    zoe.host.then(opens(
        1,
        hello(&organization, Standing::Pending, Some(answer), None),
    ));
    zoe.host.then(opens(2, done()));
    step(&zoe.client, &state, &id, NOW).unwrap();
    let joining = again(&zoe, &record).joining().clone();

    // Ada certifies Zoe. A host that says so without the log holding it
    // admits nobody.
    let certificate = organization.next(Change::Member {
        by: principal(OWNER),
        member: Certified {
            principal: principal("prn-zoe"),
            person_key: joining.person_key,
            role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
            handle: Handle::new("zoe").unwrap(),
            display_name: "Zoe".into(),
        },
    });
    let without = organization.log.clone();
    organization.log.push(certificate.clone());
    // The host states another route than the link's, inside the session
    // the link's fingerprint pins.
    let active = || {
        hello_via(
            &organization,
            Standing::Active,
            None,
            Some(certificate.clone()),
            "relay.moved:443",
        )
    };
    zoe.host.then(opens(3, active()));
    zoe.host.then(opens(4, page(&without)));
    step(&zoe.client, &state, &id, NOW).unwrap();
    assert!(!again(&zoe, &record).joining().admitted);
    let _ = zoe.host.seen();

    // The log holds it now, from the root key on: condition 1. Not joined
    // until Zoe says that Ada heard her number.
    zoe.host.then(opens(5, active()));
    zoe.host
        .then(opens(6, page(&organization.log[without.len()..])));
    assert!(matches!(
        step(&zoe.client, &state, &id, NOW),
        Ok(Stepped::Waiting(_))
    ));
    assert!(again(&zoe, &record).joining().admitted);
    assert!(zoe.organizations.find(organization.id()).unwrap().is_none());
    let after_join = asked_after(&zoe.host);
    assert_eq!(after_join.last(), Some(&(without.len() as u64)));

    assert!(again(&zoe, &record).joining().route_changed);
    let mut asked = Vec::new();
    let kept = confirm_match(&zoe.client, &state, &id, |class, request| {
        let Action::KeepJoin { inviter, .. } = request.action else {
            panic!("the joiner's confirmation");
        };
        asked.push((class, request.workspace.to_owned(), inviter.to_owned()));
        Ok(())
    })
    .unwrap()
    .expect("joined");
    // The inviter as the owners' certificate names her ("ada"), never the
    // link's hint ("Ada").
    assert_eq!(
        asked,
        [(Class::File, "Harbor".to_owned(), "ada".to_owned())]
    );
    assert_eq!(kept.joined().host.relay_endpoint, "relay.moved:443");
    assert!(zoe.organizations.joinings().unwrap().is_empty());
    let found = zoe.organizations.find(organization.id()).unwrap().unwrap();
    assert_eq!(found, kept);
    assert!(!kept.is_joining());
    let joined = kept.joined();
    assert_eq!(joined.principal.as_str(), "prn-zoe");
    assert_eq!(joined.name, "Harbor");
    assert_eq!(joined.person_key, joining.person_key);
    assert_eq!(state.joined().len(), 1);

    // The organization reads on from where the join's reading stopped. Its
    // first check in this process asks again from the first entry whose
    // device's certificate it lacks: the join's pages came without any.
    zoe.host.then(opens(7, page(&[])));
    zoe.client.follow(&kept).unwrap();
    assert_eq!(asked_after(&zoe.host), [0]);
}

/// A join is never an organization this device belongs to before it is
/// promoted: no list or lookup of organizations shows it, its hellos keep it
/// a join, and only a join the host named is made one.
#[test]
fn a_join_is_no_organization_until_it_is_promoted() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let organizations = &zoe.organizations;
    assert!(organizations.list().unwrap().is_empty());
    assert!(organizations.find(organization.id()).unwrap().is_none());
    let kept = record.kept().unwrap();
    assert!(kept.is_joining());
    let (counted, ()) = organizations.update_progress(&kept, |_| ()).unwrap();
    assert!(counted.is_joining());
    assert_eq!(organizations.joinings().unwrap().len(), 1);
    // A link spent and not named yet is no device anyone can be.
    let other = self::zoe();
    let spent = Frames::new(
        &other,
        Script {
            opens: true,
            challenge: Some(Err(HubClientError::ConnectionLost)),
            ..Script::default()
        },
    );
    let started = start(
        &other.client,
        &spent,
        &state,
        &link(&organization),
        "Zoe",
        NOW,
    );
    assert!(matches!(started, Err(Stopped::App("join.silent"))));
    let [ended] = <[_; 1]>::try_from(other.organizations.joinings().unwrap()).unwrap();
    assert!(ended.kept().is_none());
    assert!(matches!(
        other.organizations.promote(&ended),
        Err(RecordError::Changed)
    ));
    // Promotion asks both conditions of the record itself: flags set on a
    // join never answered and revealed make no organization.
    let with = |record: &JoiningRecord, organizations: &Organizations| {
        let mut joining = record.joining().clone();
        joining.admitted = true;
        joining.matched = true;
        let (record, ()) = organizations
            .update_joining(record, |_| true, |kept| *kept = joining)
            .unwrap();
        record
    };
    let flagged = with(&record, organizations);
    assert!(matches!(
        organizations.promote(&flagged),
        Err(RecordError::Changed)
    ));
    // Only a join that starts is added: none comes in already let in.
    let mut early = flagged.joining().clone();
    early.stage = Stage::Made;
    assert!(matches!(
        organizations.add_joining(early),
        Err(RecordError::Invalid("joining"))
    ));

    // A copy of the join from before it was promoted is not written back.
    let mut organization = organization;
    let zoe = self::zoe();
    let (revealed, _) = revealed_join(&mut organization, &zoe, &state);
    let stale = revealed.kept().unwrap();
    let promoted = zoe
        .organizations
        .promote(&with(&revealed, &zoe.organizations))
        .unwrap();
    assert!(!promoted.is_joining());
    assert!(matches!(
        zoe.organizations.update_progress(&stale, |_| ()),
        Err(RecordError::Changed)
    ));
    let _ = kept;
}

#[test]
fn a_link_is_read_before_anything_is_made_and_says_why_it_is_not_one() {
    let organization = Organization::new();
    let zoe = zoe();
    let organizations = &zoe.organizations;
    let link = link(&organization);
    let read = read_link(organizations, &link, NOW).unwrap();
    assert_eq!(read.organization_name, "Harbor");
    assert_eq!(read.inviter_name, "Ada");
    assert_eq!(
        read_link(organizations, "https://example.com/not-a-link", NOW).unwrap_err(),
        LinkRefused::Malformed
    );
    assert_eq!(
        read_link(organizations, &link, NOW + 60_000).unwrap_err(),
        LinkRefused::Expired
    );
    // An organization this device already belongs to is not joined again.
    let theo = &organization.member.organizations;
    assert_eq!(read_link(theo, &link, NOW).unwrap_err(), LinkRefused::Held);
    // Nothing was made or kept for any of it.
    assert!(organizations.joinings().unwrap().is_empty());
}

#[test]
fn a_join_given_up_drops_its_keys_stays_until_its_link_ran_out_then_goes() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    // No number yet to confirm.
    assert!(matches!(
        confirm_match(&zoe.client, &state, record.id(), |_, _| Ok(())),
        Err(Stopped::App("join.no_code"))
    ));
    assert!(matches!(
        dismiss(&zoe.client, &state, record.id()),
        Err(Stopped::App("join.running"))
    ));
    cancel(&zoe.client, &state, record.id()).unwrap();
    let ended = again(&zoe, &record);
    assert_eq!(
        ended.joining().stage,
        Stage::Ended {
            reason: "join.cancelled".into()
        }
    );
    assert!(!keys_sign(&zoe, ended.joining()));
    dismiss(&zoe.client, &state, record.id()).unwrap();
    assert!(again(&zoe, &record).joining().dismissed);
    // Hidden, and still the link's: it is not run again.
    let link = link(&organization);
    assert_eq!(
        read_link(&zoe.organizations, &link, NOW).unwrap_err(),
        LinkRefused::Spent
    );
    // A day after the invite ran out, it goes.
    let expired = record.joining().expires_at_ms + ENDED_KEPT_MS;
    assert!(matches!(
        step(&zoe.client, &state, record.id(), expired),
        Ok(Stepped::Done)
    ));
    assert!(zoe.organizations.find_joining(record.id()).is_ok());
    step(&zoe.client, &state, record.id(), expired + 1).unwrap();
    assert!(zoe.organizations.joinings().unwrap().is_empty());
}

/// The host closing in order before it says anything: its silence (9.4).
fn silent() -> Step {
    Step {
        signs: true,
        opened: None,
        ended: Err(HubClientError::Silent),
    }
}

/// Zoe's join, answered by Ada and revealed, and Ada's certificate of Zoe
/// as the next entry of the log.
fn revealed_join(
    organization: &mut Organization,
    zoe: &Zoe,
    state: &JoinState,
) -> (JoiningRecord, LogEntry) {
    let record = waiting_join(organization, zoe, state);
    let answer = answer_of(organization, record.joining(), Random::new([4; 32]));
    zoe.host.then(opens(
        1,
        hello(organization, Standing::Pending, Some(answer), None),
    ));
    zoe.host.then(opens(2, done()));
    step(&zoe.client, state, record.id(), NOW).unwrap();
    let record = again(zoe, &record);
    let certificate = organization.next(Change::Member {
        by: principal(OWNER),
        member: Certified {
            principal: principal("prn-zoe"),
            person_key: record.joining().person_key,
            role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
            handle: Handle::new("zoe").unwrap(),
            display_name: "Zoe".into(),
        },
    });
    organization.log.push(certificate.clone());
    let _ = zoe.host.seen();
    (record, certificate)
}

/// A reveal whose answer was lost is sent again, under the same client id.
/// A host that let Zoe in since says she is a member: that is a reveal it
/// took, and the join goes on to its certificate.
#[test]
fn a_reveal_whose_answer_was_lost_is_sent_again_and_held_once_she_is_in() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let answer = answer_of(&organization, record.joining(), Random::new([4; 32]));
    let pending = hello(&organization, Standing::Pending, Some(answer), None);
    zoe.host.then(opens(1, pending.clone()));
    zoe.host.then(lost());
    assert!(matches!(
        step(&zoe.client, &state, record.id(), NOW),
        Ok(Stepped::Waiting(_))
    ));
    let lost_reveal = zoe.host.seen().pop().unwrap().client_id;
    let Stage::Answered { revealed, .. } = again(&zoe, &record).joining().stage.clone() else {
        panic!("answered");
    };
    assert!(!revealed);

    let mut organization = organization;
    let certificate = organization.next(Change::Member {
        by: principal(OWNER),
        member: Certified {
            principal: principal("prn-zoe"),
            person_key: record.joining().person_key,
            role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
            handle: Handle::new("zoe").unwrap(),
            display_name: "Zoe".into(),
        },
    });
    organization.log.push(certificate.clone());
    let in_already = json!({ "frame": "refused", "document": { "refused": "already_member" } });
    // The lost reveal was a hello all the same: the host's count goes on.
    zoe.host.then(opens(
        3,
        hello(&organization, Standing::Active, None, Some(certificate)),
    ));
    zoe.host.then(refused(4, in_already));
    zoe.host.then(opens(5, page(&organization.log)));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    let seen = zoe.host.seen();
    assert_eq!(seen[1].client_id, lost_reveal);
    let record = again(&zoe, &record);
    assert!(record.joining().admitted);
    assert!(matches!(
        record.joining().stage,
        Stage::Answered { revealed: true, .. }
    ));
}

/// A host that says a join is let in before its device is active, or before
/// this app answered and revealed it, admits nobody: no log is read for it.
#[test]
fn a_join_is_not_admitted_before_it_is_active_and_revealed() {
    let mut organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let named_only = organization.next(Change::Member {
        by: principal(OWNER),
        member: Certified {
            principal: principal("prn-zoe"),
            person_key: record.joining().person_key,
            role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
            handle: Handle::new("zoe").unwrap(),
            display_name: "Zoe".into(),
        },
    });
    // Named, not answered: active and certified, all the same.
    let early = hello(&organization, Standing::Active, None, Some(named_only));
    zoe.host.then(opens(1, early));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    assert!(!again(&zoe, &record).joining().admitted);
    assert_eq!(zoe.host.seen().len(), 1);

    let zoe = self::zoe();
    let (record, certificate) = revealed_join(&mut organization, &zoe, &state);
    // Revealed, and still pending though it carries a certificate.
    zoe.host.then(opens(
        3,
        hello(&organization, Standing::Pending, None, Some(certificate)),
    ));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    assert!(!again(&zoe, &record).joining().admitted);
    assert_eq!(zoe.host.seen().len(), 1);

    // Answered, and its random never taken: a host that says active with a
    // certificate all the same admits nobody.
    let zoe = self::zoe();
    let record = waiting_join(&organization, &zoe, &state);
    let answer = answer_of(&organization, record.joining(), Random::new([4; 32]));
    zoe.host.then(opens(
        1,
        hello(&organization, Standing::Pending, Some(answer), None),
    ));
    zoe.host.then(lost());
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    let unrevealed = organization.next(Change::Member {
        by: principal(OWNER),
        member: Certified {
            principal: principal("prn-zoe"),
            person_key: record.joining().person_key,
            role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
            handle: Handle::new("zoe").unwrap(),
            display_name: "Zoe".into(),
        },
    });
    let mut with_it = organization.log.clone();
    with_it.push(unrevealed.clone());
    let _ = zoe.host.seen();
    zoe.host.then(opens(
        3,
        hello(&organization, Standing::Active, None, Some(unrevealed)),
    ));
    zoe.host.then(lost());
    zoe.host.then(opens(5, page(&with_it)));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    assert!(!again(&zoe, &record).joining().admitted);
    // The hello and the reveal sent again; no log was read for it.
    assert_eq!(zoe.host.seen().len(), 2);
}

/// A log that shows Zoe removed ends her join, and keeps it: the link it
/// spent is not run again (5.2).
#[test]
fn a_join_whose_log_shows_it_removed_ends_and_stays_the_link_s() {
    let mut organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let (record, certificate) = revealed_join(&mut organization, &zoe, &state);
    let removal = organization.removal_of("prn-zoe", record.joining().person_key);
    let removal = organization.next(removal);
    organization.log.push(removal);
    zoe.host.then(opens(
        3,
        hello(&organization, Standing::Active, None, Some(certificate)),
    ));
    zoe.host.then(opens(4, page(&organization.log)));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    let ended = again(&zoe, &record);
    assert_eq!(
        ended.joining().stage,
        Stage::Ended {
            reason: "removed".into()
        }
    );
    assert!(!keys_sign(&zoe, ended.joining()));
    assert_eq!(
        read_link(&zoe.organizations, &link(&organization), NOW).unwrap_err(),
        LinkRefused::Spent
    );
}

/// An end is kept before the keys go: a stop in between leaves an ended
/// join, never one that goes on without keys, and the next look drops them.
#[test]
fn an_end_cut_short_leaves_an_ended_join_whose_keys_the_next_look_drops() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    assert!(stopping_at("ended", || {
        let _ = cancel(&zoe.client, &state, record.id());
    }));
    let ended = again(&zoe, &record);
    assert!(matches!(ended.joining().stage, Stage::Ended { .. }));
    assert!(keys_sign(&zoe, ended.joining()));
    assert!(matches!(
        step(&zoe.client, &state, record.id(), NOW),
        Ok(Stepped::Done)
    ));
    assert!(!keys_sign(&zoe, ended.joining()));
}

/// The background look forgets a join left before frame 1 only as it saw
/// it: one whose three frames went on since is not forgotten from under
/// them.
#[test]
fn a_join_is_forgotten_only_as_it_was_seen() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let frames = Frames::new(
        &zoe,
        Script {
            opens: true,
            challenge: Some(Ok(challenge(&organization))),
            joined: Some(Ok(joined_as("zoe"))),
            ..Script::default()
        },
    );
    start(
        &zoe.client,
        &frames,
        &state,
        &link(&organization),
        "Zoe",
        NOW,
    )
    .unwrap();
    let made = frames.script.lock().unwrap().made.take().unwrap();
    assert_eq!(made.joining().stage, Stage::Made);
    assert!(matches!(
        zoe.organizations.forget_joining(&made),
        Err(RecordError::Changed)
    ));
    assert!(again(&zoe, &made).joining().named().is_some());
}

fn refusal_of(refusal: Refusal) -> Value {
    json!({ "frame": "refused", "document": serde_json::to_value(refusal).unwrap() })
}

/// Only the inviter turning the join away, three silences or the person end
/// it (5.5). A busy host is asked again once it said, and any other refusal
/// leaves the join waiting.
#[test]
fn a_busy_host_is_asked_again_later_and_no_other_refusal_ends_a_join() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let busy = Refusal::Busy {
        retry_after_ms: 120_000,
    };
    zoe.host.then(refused(1, refusal_of(busy)));
    let Ok(Stepped::Waiting(after)) = step(&zoe.client, &state, record.id(), NOW) else {
        panic!("waiting");
    };
    assert!(after >= Duration::from_secs(120), "{after:?}");
    // One that says it is busy for ever is asked again within the hour.
    let busy = Refusal::Busy {
        retry_after_ms: u64::MAX,
    };
    zoe.host.then(refused(2, refusal_of(busy)));
    let Ok(Stepped::Waiting(after)) = step(&zoe.client, &state, record.id(), NOW) else {
        panic!("waiting");
    };
    assert!(after <= Duration::from_millis(MAX_BUSY_MS), "{after:?}");
    for (uses, other) in [(3, Refusal::UnknownPrincipal), (4, Refusal::NotAnswered)] {
        zoe.host.then(refused(uses, refusal_of(other)));
        assert!(matches!(
            step(&zoe.client, &state, record.id(), NOW),
            Ok(Stepped::Waiting(_))
        ));
    }
    let still = again(&zoe, &record);
    assert!(still.joining().named().is_some());
    assert!(keys_sign(&zoe, still.joining()));
}

/// A join that ended keeps its own link from running again, and nothing
/// else: the same person is invited anew with another link.
#[test]
fn an_ended_join_blocks_only_its_own_link() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    cancel(&zoe.client, &state, record.id()).unwrap();
    let again_link = link_for(&organization, "inv-2", 51);
    assert!(read_link(&zoe.organizations, &again_link, NOW).is_ok());
    let frames = Frames::new(
        &zoe,
        Script {
            opens: true,
            challenge: Some(Ok(invitation_for(
                &organization,
                OWNER,
                &organization.owner.1,
                51,
            ))),
            joined: Some(Ok(joined_as("zoe"))),
            ..Script::default()
        },
    );
    let anew = start(&zoe.client, &frames, &state, &again_link, "Zoe", NOW).unwrap();
    assert!(anew.joining().named().is_some());
    assert_eq!(
        read_link(&zoe.organizations, &link(&organization), NOW).unwrap_err(),
        LinkRefused::Spent
    );
    // A join that goes on holds the workspace against a third link.
    assert_eq!(
        read_link(
            &zoe.organizations,
            &link_for(&organization, "inv-3", 52),
            NOW
        )
        .unwrap_err(),
        LinkRefused::Held
    );
}

/// A hello for this device as another principal or device, or with a
/// certificate that is not this person's own as the inviter signed it,
/// admits nobody and reads no log.
#[test]
fn only_this_person_s_own_certificate_by_the_inviter_admits_them() {
    let mut organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let (record, good) = revealed_join(&mut organization, &zoe, &state);
    let joining = record.joining();
    let zoe_as = |person_key, display_name: &str| Certified {
        principal: principal("prn-zoe"),
        person_key,
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        handle: Handle::new("zoe").unwrap(),
        display_name: display_name.to_owned(),
    };
    let head = organization.head();
    let by_theo = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        head,
        Change::Member {
            by: principal(THEO),
            member: zoe_as(joining.person_key, "Zoe"),
        },
    );
    let other_key = organization.next(Change::Member {
        by: principal(OWNER),
        member: zoe_as(test_key(77), "Zoe"),
    });
    let other_name = organization.next(Change::Member {
        by: principal(OWNER),
        member: zoe_as(joining.person_key, "Zed"),
    });
    let mut uses = 2;
    let mut asks = |hello: Value| {
        uses += 1;
        zoe.host.then(opens(uses, hello));
        step(&zoe.client, &state, record.id(), NOW).unwrap();
        assert!(!again(&zoe, &record).joining().admitted);
        assert_eq!(zoe.host.seen().len(), 1);
    };
    for certificate in [by_theo, other_key, other_name] {
        asks(hello(
            &organization,
            Standing::Active,
            None,
            Some(certificate),
        ));
    }
    for (principal_id, device) in [("prn-zed", "mdev-zoe"), ("prn-zoe", "mdev-other")] {
        let mut active = hello(&organization, Standing::Active, None, Some(good.clone()));
        let you = active.pointer_mut("/document/with/you").expect("a hello");
        you["principal"] = json!(principal_id);
        you["device"] = json!(device);
        asks(active);
    }
}

/// A certificate the log has but passed over, as one signed by an inviter
/// removed before it, lets nobody in: condition 1 is on one that took effect.
#[test]
fn a_certificate_the_log_passed_over_admits_nobody() {
    let mut organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let answer = answer_of(&organization, record.joining(), Random::new([4; 32]));
    zoe.host.then(opens(
        1,
        hello(&organization, Standing::Pending, Some(answer), None),
    ));
    zoe.host.then(opens(2, done()));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    // Bea, an owner, removes Ada; then Ada's key certifies Zoe.
    let (_bea_home, bea_store) = test_file_store();
    let bea = OrganizationKeys::generate(&bea_store).unwrap();
    organization.certify("prn-bea", *bea.person(), "organization.owner", "bea");
    let removal = organization.signed_by(
        &bea,
        *bea.person(),
        organization.head(),
        Change::Removal {
            by: principal("prn-bea"),
            departed: Departed {
                principal: principal(OWNER),
                person_key: *organization.owner.1.person(),
                at_ms: 1,
            },
        },
    );
    organization.log.push(removal);
    let certificate = organization.next(Change::Member {
        by: principal(OWNER),
        member: Certified {
            principal: principal("prn-zoe"),
            person_key: record.joining().person_key,
            role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
            handle: Handle::new("zoe").unwrap(),
            display_name: "Zoe".into(),
        },
    });
    organization.log.push(certificate.clone());
    let _ = zoe.host.seen();
    zoe.host.then(opens(
        3,
        hello(
            &organization,
            Standing::Active,
            None,
            Some(certificate.clone()),
        ),
    ));
    zoe.host.then(opens(4, page(&organization.log)));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    assert!(!again(&zoe, &record).joining().admitted);
    // The log holds the entry; it let nobody in.
    let kept = again(&zoe, &record).kept().unwrap();
    let followed = zoe.client.followed(&kept).unwrap();
    let followed = lock(&followed);
    let seq = certificate.statement.seq;
    assert_eq!(
        followed.log.hash_at(seq),
        certificate.hash(organization.id())
    );
    assert!(followed
        .log
        .person(&principal("prn-zoe"))
        .is_none_or(|zoe| zoe.came.is_none()));
}

/// A join that a stalled look ended while its frames ran is not named over
/// its end: frame 3 does not go, and its keys stay gone.
#[test]
fn a_join_ended_while_its_frames_run_stays_ended() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let frames = Frames::new(
        &zoe,
        Script {
            opens: true,
            challenge: Some(Ok(challenge(&organization))),
            end_at_commit: true,
            ..Script::default()
        },
    );
    let started = start(
        &zoe.client,
        &frames,
        &state,
        &link(&organization),
        "Zoe",
        NOW,
    );
    assert!(started.is_err());
    assert_eq!(frames.written().len(), 1);
    let [ended] = <[_; 1]>::try_from(zoe.organizations.joinings().unwrap()).unwrap();
    assert!(matches!(ended.joining().stage, Stage::Ended { .. }));
    assert!(!keys_sign(&zoe, ended.joining()));
}

/// A hello's count is not saved for a join that ended: refused before
/// anything is written.
#[test]
fn an_ended_join_s_count_is_refused_before_it_is_written() {
    let organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let record = waiting_join(&organization, &zoe, &state);
    let kept = record.kept().unwrap();
    cancel(&zoe.client, &state, record.id()).unwrap();
    let before = again(&zoe, &record);
    assert!(matches!(
        zoe.organizations.update_progress(&kept, |_| ()),
        Err(RecordError::Changed)
    ));
    assert_eq!(again(&zoe, &record), before);
}

/// Once condition 1 held, a host that says the device was revoked is
/// followed with its proof, and a removal the log proves ends the join.
#[test]
fn a_join_let_in_and_then_removed_ends_by_the_log() {
    let mut organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let (record, certificate) = revealed_join(&mut organization, &zoe, &state);
    zoe.host.then(opens(
        3,
        hello(&organization, Standing::Active, None, Some(certificate)),
    ));
    zoe.host.then(opens(4, page(&organization.log)));
    step(&zoe.client, &state, record.id(), NOW).unwrap();
    assert!(again(&zoe, &record).joining().admitted);
    let removal = organization.removal_of("prn-zoe", record.joining().person_key);
    let removal = organization.next(removal);
    zoe.host
        .then(refused(5, revoked(removal.clone(), Vec::new())));
    zoe.host.then(opens(6, page(&[removal])));
    assert!(matches!(
        step(&zoe.client, &state, record.id(), NOW),
        Ok(Stepped::Done)
    ));
    let ended = again(&zoe, &record);
    assert_eq!(
        ended.joining().stage,
        Stage::Ended {
            reason: "removed".into()
        }
    );
    assert!(!keys_sign(&zoe, ended.joining()));
}

/// Promotion is one sealed write: cut short before it, the join stays one;
/// once it happened, the next read finds the organization.
#[test]
fn a_promotion_cut_short_is_a_join_or_an_organization_never_half() {
    let mut organization = Organization::new();
    let zoe = zoe();
    let state = JoinState::default();
    let (record, _) = revealed_join(&mut organization, &zoe, &state);
    let ready = |joining: &mut Joining| {
        joining.admitted = true;
        joining.matched = true;
    };
    let (record, ()) = zoe
        .organizations
        .update_joining(&record, |_| true, ready)
        .unwrap();
    assert!(stopping_at("sealed", || {
        let _ = zoe.organizations.promote(&record);
    }));
    assert!(zoe.organizations.find(organization.id()).unwrap().is_none());
    let record = again(&zoe, &record);
    assert!(stopping_at("committed", || {
        let _ = zoe.organizations.promote(&record);
    }));
    let promoted = zoe.organizations.find(organization.id()).unwrap().unwrap();
    assert!(!promoted.is_joining());
    assert!(zoe.organizations.joinings().unwrap().is_empty());
}
