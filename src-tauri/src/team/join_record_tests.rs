use dure_team::frame::ToHost;
use dure_team::host::MAX_INVITE_CONVERSATIONS;
use dure_team::host::{Command, PendingJoin, Reply};
use dure_team::id::ResourceId;
use dure_team::id::{DeviceId, DeviceKind, Handle, InviteId, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::{
    Change, Commitment, DeviceCertificate, Entry, IdentityKeys, JoinerKeys, KeyUnavailable,
    LogHead, Member as LogMember, MemberDevice, MembershipLog, Random, Signature, Signed,
    SigningInput,
};
use dure_team::invite_link::InviteLink;
use dure_team::names::role;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

use super::super::keys::{test_key, verify};
use super::super::management::SealedState;
use super::super::record::tests::stopping_at;
use super::super::record::Kept;
#[cfg(unix)]
use super::super::test_host::saves_fail;
use super::super::test_host::{answered as answer_frame, client, member, opens, Member, TestHost};
use super::*;
use dure_team::host::{Answer, PendingJoinsPage, Query};

const NOW: u64 = 1_000;
const INVITE: u8 = 30;
const ZOE: u8 = 31;
const ZOE_DEVICE: u8 = 32;
const OTHER: u8 = 33;

/// Signs with the test key of any byte, as the joiner's app and the link do.
struct Seeds;

impl IdentityKeys for Seeds {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        verify(key, input.as_bytes(), signature)
    }

    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        let byte = (0..=u8::MAX)
            .find(|byte| test_key(*byte) == *key)
            .ok_or(KeyUnavailable)?;
        let pair = Ed25519KeyPair::from_seed_unchecked(&[byte; 32]).map_err(|_| KeyUnavailable)?;
        let signed: [u8; 64] = pair
            .sign(input.as_bytes())
            .as_ref()
            .try_into()
            .map_err(|_| KeyUnavailable)?;
        Ok(Signature::new(signed))
    }
}

fn organization() -> OrgId {
    OrgId::new("org-harbor").unwrap()
}

fn invite_id() -> InviteId {
    InviteId::new("inv-1").unwrap()
}

fn zoe(display_name: &str) -> Joiner {
    Joiner {
        principal: PrincipalId::new("prn-zoe").unwrap(),
        device: DeviceId::new("mdev-zoe").unwrap(),
        person_key: test_key(ZOE),
        device_key: test_key(ZOE_DEVICE),
        display_name: display_name.to_owned(),
        device_kind: DeviceKind::new("desktop").unwrap(),
        keystore_class: KeystoreClass::new("os_bound").unwrap(),
    }
}

/// What Zoe committed to, and shows once she holds an answer.
fn zoes_random() -> Random {
    Random::new([9; 32])
}

/// Zoe's join under the invite of `signed_with`, as a host lists it.
fn waiting(joiner: Joiner, signed_with: u8, revealed: Option<Random>) -> PendingJoin {
    let organization = organization();
    let keys = JoinerKeys {
        invite_key: test_key(INVITE),
        person_key: joiner.person_key,
        device_key: joiner.device_key,
        random: zoes_random(),
    };
    let device_certificate =
        Signed::sign(joiner.device(), &organization, &Seeds, &joiner.person_key).unwrap();
    let request = Signed::sign(joiner, &organization, &Seeds, &test_key(signed_with)).unwrap();
    PendingJoin {
        invite: invite_id(),
        handle: Handle::new("zoe").unwrap(),
        commitment: keys.commitment(),
        request,
        device_certificate,
        random: revealed,
    }
}

fn open_invite() -> OwnInvite {
    OwnInvite {
        id: invite_id(),
        key: test_key(INVITE),
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: Vec::new(),
        expires_at_ms: NOW + 10_000,
        state: InviteState::Open,
    }
}

fn invites() -> Invites {
    let mut invites = Invites::default();
    invites.add(open_invite(), NOW).unwrap();
    invites
}

/// The certificate of a device of Theo's that came with the log.
fn device_of(id: &str, key: u8) -> DeviceCertificate {
    let device = MemberDevice {
        principal: PrincipalId::new("prn-theo").unwrap(),
        device: DeviceId::new(id).unwrap(),
        device_key: test_key(key),
        device_kind: DeviceKind::new("desktop").unwrap(),
        keystore_class: KeystoreClass::new("os_bound").unwrap(),
    };
    Signed::sign(device, &organization(), &Seeds, &test_key(key)).unwrap()
}

/// A log whose one entry says that `member` founded the organization.
fn led_by(member: &Member) -> MembershipLog {
    let joined = member.kept.joined();
    let person = LogMember {
        principal: joined.principal.clone(),
        person_key: joined.person_key,
        role: RoleName::new(role::ORGANIZATION_OWNER).unwrap(),
        handle: Handle::new("theo").unwrap(),
        display_name: "Theo".into(),
    };
    let first = Entry {
        seq: 1,
        prev: LogHead::START.hash,
        change: Change::Member {
            by: joined.principal.clone(),
            member: person,
        },
    };
    let (organization, root_key) = (&joined.organization, &joined.root_key);
    let first = Signed::sign(first, organization, &member.keys, &joined.person_key).unwrap();
    let mut log = MembershipLog::read_by(joined.person_key, Default::default());
    log.extend(organization, root_key, &member.keys, [&first])
        .unwrap();
    log
}

fn sealed(log: &MembershipLog) -> SealedState<'_> {
    SealedState {
        name: "Harbor",
        log,
    }
}

/// `member`'s record with the open invite kept.
fn with_invite(member: &Member) -> Kept {
    let (kept, added) = member
        .organizations
        .update_invites(&member.kept, |invites| invites.add(open_invite(), NOW))
        .unwrap();
    added.unwrap();
    kept
}

/// The one command the host was sent last.
fn sent(host: &TestHost) -> Command {
    let seen = host.seen();
    let last = seen.last().expect("a call");
    let read: ToHost<Command> = serde_json::from_slice(&last.frames[0]).unwrap();
    match read {
        ToHost::Command { document, .. } => document,
        other => panic!("{other:?}"),
    }
}

fn kept_again(member: &Member) -> Kept {
    member
        .organizations
        .find(&organization())
        .unwrap()
        .expect("the record")
}

#[test]
fn an_owner_answers_only_the_join_its_record_allows() {
    let member = member();
    let log = led_by(&member);
    let invites = invites();
    let devices = [device_of("mdev-theo-laptop", 41)];
    let answers = |join: &PendingJoin, now_ms| {
        invites.may_answer(join, &organization(), &log, &devices, &member.keys, now_ms)
    };
    assert_eq!(answers(&waiting(zoe("Zoe"), INVITE, None), NOW), Ok(()));
    // Signed with another key than the invite's.
    let forged = waiting(zoe("Zoe"), OTHER, None);
    assert_eq!(answers(&forged, NOW), Err(NotAnswered::Request));
    // Under an invite this app does not have, or one that ran out.
    let mut elsewhere = waiting(zoe("Zoe"), INVITE, None);
    elsewhere.invite = InviteId::new("inv-2").unwrap();
    assert_eq!(answers(&elsewhere, NOW), Err(NotAnswered::NotOpen));
    let late = NOW + 10_000;
    assert_eq!(
        answers(&waiting(zoe("Zoe"), INVITE, None), late),
        Err(NotAnswered::NotOpen)
    );
    // A device certificate that is not Zoe's, or for another device.
    let mut theirs = waiting(zoe("Zoe"), INVITE, None);
    let mut other_device = zoe("Zoe").device();
    other_device.device_key = test_key(OTHER);
    theirs.device_certificate =
        Signed::sign(other_device, &organization(), &Seeds, &test_key(ZOE)).unwrap();
    assert_eq!(answers(&theirs, NOW), Err(NotAnswered::Device));
    // Someone the log has, by id or by key: as a person's key or as a
    // device's.
    let theos = member.kept.joined();
    let mut by_id = zoe("Zoe");
    by_id.principal = theos.principal.clone();
    let mut by_key = zoe("Zoe");
    by_key.person_key = theos.person_key;
    let mut as_device = zoe("Zoe");
    as_device.device_key = theos.person_key;
    // A device whose certificate came with the log, by id or by key.
    let mut theirs_by_key = zoe("Zoe");
    theirs_by_key.device_key = test_key(41);
    let mut theirs_by_id = zoe("Zoe");
    theirs_by_id.device = DeviceId::new("mdev-theo-laptop").unwrap();
    for known in [by_id, theirs_by_key, theirs_by_id] {
        let join = waiting(known.clone(), INVITE, None);
        assert_eq!(answers(&join, NOW), Err(NotAnswered::Known), "{known:?}");
    }
    // Theo's own key signs nothing here, so those are asked directly.
    for joiner in [by_key, as_device] {
        assert!(super::known(&joiner, &log, &devices), "{joiner:?}");
    }
    assert!(!super::known(&zoe("Zoe"), &log, &devices));
    // A name that could be read as a code, also by letters drawn as digits.
    for name in ["Zoe 1234", "Zoe 12З4"] {
        let numbered = waiting(zoe(name), INVITE, None);
        assert_eq!(answers(&numbered, NOW), Err(NotAnswered::Number), "{name}");
    }
}

#[test]
fn an_invite_is_answered_once_with_one_random() {
    let mut invites = invites();
    let join = waiting(zoe("Zoe"), INVITE, None);
    let random = Random::new([5; 32]);
    assert_eq!(invites.answer(&join, random), Ok(()));
    assert_eq!(
        invites.answer(&join, Random::new([6; 32])),
        Err(NotAnswered::NotOpen)
    );
    let zoe_id = &join.request.statement.principal;
    let answered = invites
        .answered(&invite_id(), zoe_id, NOW)
        .expect("answered");
    assert_eq!(answered.random, random);
    // Only what opens her commitment admits her, with the invite's role.
    assert!(answered.admitted(Random::new([8; 32])).is_none());
    let admitted = answered.admitted(zoes_random()).expect("admitted");
    assert_eq!(admitted.random, random);
    assert_eq!(admitted.role.as_str(), role::ORGANIZATION_MEMBER);
    // Nobody else's, and not once the invite ran out (4.7 rule 4).
    let someone = PrincipalId::new("prn-someone").unwrap();
    assert!(invites.answered(&invite_id(), &someone, NOW).is_none());
    assert!(invites
        .answered(&invite_id(), zoe_id, NOW + 10_000)
        .is_none());
    assert!(invites.answered_by(zoe_id, NOW + 10_000).is_none());
    // An answered invite is made by answering alone.
    let mut fresh = Invites::default();
    let answered = OwnInvite {
        state: invites.iter().next().unwrap().state.clone(),
        ..open_invite()
    };
    assert_eq!(fresh.add(answered, NOW), Err(NotKept::NotOpen));
    invites.decide(&invite_id());
    assert!(invites.answered(&invite_id(), zoe_id, NOW).is_none());
}

#[test]
fn a_record_keeps_so_many_invites_and_drops_what_ran_out_long_ago() {
    let mut invites = Invites::default();
    for at in 0..MAX_INVITES {
        let invite = OwnInvite {
            id: InviteId::new(format!("inv-{at}")).unwrap(),
            key: test_key(u8::try_from(at).unwrap()),
            ..open_invite()
        };
        invites.add(invite, NOW).unwrap();
    }
    let one_more = OwnInvite {
        id: InviteId::new("inv-more").unwrap(),
        key: test_key(200),
        ..open_invite()
    };
    assert!(!invites.has_room(NOW));
    assert_eq!(invites.add(one_more.clone(), NOW), Err(NotKept::Full));
    let same_key = OwnInvite {
        id: InviteId::new("inv-again").unwrap(),
        ..open_invite()
    };
    let mut fresh = Invites::default();
    fresh.add(open_invite(), NOW).unwrap();
    assert_eq!(fresh.add(same_key, NOW), Err(NotKept::Exists));
    // A day after they ran out, they are gone and make room.
    let later = NOW + 10_000 + KEPT_AFTER_MS;
    assert!(invites.has_room(later));
    assert_eq!(invites.add(one_more, later), Ok(()));
    assert_eq!(invites.iter().count(), 1);
}

#[test]
fn a_lost_invite_reply_allows_only_withdrawing_the_founders_signed_key() {
    let member = member();
    let host = TestHost::new(&member.organizations, [super::super::test_host::lost()]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let draft = InviteDraft {
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: vec![ResourceId::new("questions").unwrap()],
        expires_at_ms: NOW + 10_000,
    };
    assert!(invite(&client, &member.kept, sealed(&log), "Theo", draft, NOW).is_err());
    let Command::Invite { statement } = sent(&host) else {
        panic!("an invitation");
    };
    let kept = kept_again(&member);
    assert_eq!(kept.joined().invites.iter().count(), 0);
    let proof = |signed| {
        answer_frame(Answer::PendingJoins(PendingJoinsPage {
            joins: Vec::new(),
            withdrawable: Some(Box::new(signed)),
            next: None,
        }))
    };
    let mut changed = statement.clone();
    changed.statement.key = test_key(OTHER);
    host.then(opens(1, proof(changed)));
    assert!(withdrawable(&client, &kept, NOW).unwrap().is_none());
    host.then(opens(2, proof(statement.clone())));
    let listed = withdrawable(&client, &kept, NOW).unwrap().unwrap();
    assert_eq!(listed, statement.statement);
    host.then(opens(3, proof(statement.clone())));
    assert!(matches!(
        cancel(&client, &kept, sealed(&log), &test_key(OTHER), NOW),
        Err(JoinFailed::NotAllowed(_))
    ));
    host.then(opens(4, proof(statement)));
    host.then(opens(
        5,
        json!({ "frame": "reply", "document": { "reply": "done" } }),
    ));
    cancel(&client, &kept, sealed(&log), &listed.key, NOW).unwrap();
    assert_eq!(sent(&host), Command::CancelInvite { key: listed.key });
    assert_eq!(kept_again(&member).joined().invites.iter().count(), 0);
}

#[test]
fn an_invite_s_link_holds_the_key_the_record_keeps() {
    let member = member();
    let invited =
        json!({ "frame": "reply", "document": { "reply": "invited", "invite": "inv-1" } });
    let host = TestHost::new(&member.organizations, [opens(1, invited)]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let draft = InviteDraft {
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: Vec::new(),
        expires_at_ms: NOW + 10_000,
    };
    let made = invite(&client, &member.kept, sealed(&log), "Theo", draft, NOW).unwrap();
    assert!(matches!(sent(&host), Command::Invite { .. }));
    let document = invite_link::unwrap(&made.link).unwrap();
    let link = InviteLink::read(&document).unwrap();
    let pair = Ed25519KeyPair::from_seed_unchecked(link.invite_key.as_bytes()).unwrap();
    let kept = kept_again(&member);
    let [own] = kept
        .joined()
        .invites
        .iter()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(own.key.as_bytes().as_slice(), pair.public_key().as_ref());
    assert_eq!((own.id.as_str(), &own.state), ("inv-1", &InviteState::Open));
    assert_eq!(link.organization_name, "Harbor");
    assert_eq!(link.inviter_name, "Theo");
    assert_eq!(link.root_key, kept.joined().root_key);
}

#[test]
fn an_answer_carries_the_random_kept_before_it_went_out() {
    let member = member();
    let kept = with_invite(&member);
    let done = || {
        opens(
            1,
            json!({ "frame": "reply", "document": { "reply": "done" } }),
        )
    };
    let host = TestHost::new(&member.organizations, [done()]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let join = waiting(zoe("Zoe"), INVITE, None);
    answer(&client, &kept, &log, &[], &join, NOW).unwrap();
    let kept = kept_again(&member);
    let zoe_id = &join.request.statement.principal;
    let random = kept
        .joined()
        .invites
        .answered(&invite_id(), zoe_id, NOW)
        .expect("kept")
        .random;
    let Command::AnswerJoin {
        answer: sent_answer,
        ..
    } = sent(&host)
    else {
        panic!("an answer");
    };
    assert_eq!(sent_answer.random, random);
    // Sent again, it is the same random.
    host.then(opens(
        2,
        json!({ "frame": "reply", "document": { "reply": "done" } }),
    ));
    answer(&client, &kept, &log, &[], &join, NOW).unwrap();
    let Command::AnswerJoin { answer: again, .. } = sent(&host) else {
        panic!("an answer");
    };
    assert_eq!(again.random, random);
}

#[test]
fn nothing_is_answered_before_the_random_is_kept() {
    let member = member();
    let kept = with_invite(&member);
    let host = TestHost::new(&member.organizations, []);
    let client = client(&member, &host);
    let log = led_by(&member);
    let join = waiting(zoe("Zoe"), INVITE, None);
    // Stopped before the write: nothing sent, nothing kept.
    assert!(stopping_at("sealed", || {
        let _ = answer(&client, &kept, &log, &[], &join, NOW);
    }));
    assert!(host.seen().is_empty());
    let zoe_id = join.request.statement.principal.clone();
    let open = kept_again(&member);
    assert!(open
        .joined()
        .invites
        .answered(&invite_id(), &zoe_id, NOW)
        .is_none());
    // Stopped once the write happened: nothing sent, and the random kept is
    // the one that goes out next.
    assert!(stopping_at("committed", || {
        let _ = answer(&client, &open, &log, &[], &join, NOW);
    }));
    assert!(host.seen().is_empty());
    let kept = kept_again(&member);
    let random = kept
        .joined()
        .invites
        .answered(&invite_id(), &zoe_id, NOW)
        .expect("kept")
        .random;
    host.then(opens(
        1,
        json!({ "frame": "reply", "document": { "reply": "done" } }),
    ));
    answer(&client, &kept, &log, &[], &join, NOW).unwrap();
    let Command::AnswerJoin {
        answer: sent_answer,
        ..
    } = sent(&host)
    else {
        panic!("an answer");
    };
    assert_eq!(sent_answer.random, random);
}

#[test]
fn an_owner_admits_only_whom_the_record_answered_and_decides_the_invite() {
    let member = member();
    let kept = with_invite(&member);
    let (kept, answered) = member
        .organizations
        .update_invites(&kept, |invites| {
            invites.answer(&waiting(zoe("Zoe"), INVITE, None), Random::new([5; 32]))
        })
        .unwrap();
    answered.unwrap();
    let host = TestHost::new(&member.organizations, []);
    let client = client(&member, &host);
    let log = led_by(&member);
    // What does not open her commitment admits nobody, and asks nothing.
    let wrong = waiting(zoe("Zoe"), INVITE, Some(Random::new([8; 32])));
    let refused = admit(&client, &kept, sealed(&log), &wrong, NOW);
    assert!(matches!(
        refused,
        Err(JoinFailed::NotAllowed(NotAnswered::Another))
    ));
    // Nor does a join the host lists under her id that is not the one the
    // record answered: under another invite, or with another commitment.
    let mut elsewhere = waiting(zoe("Zoe"), INVITE, Some(zoes_random()));
    elsewhere.invite = InviteId::new("inv-2").unwrap();
    let mut recommitted = waiting(zoe("Zoe"), INVITE, Some(zoes_random()));
    recommitted.commitment = Commitment::new([1; 32]);
    for other in [elsewhere, recommitted] {
        let refused = admit(&client, &kept, sealed(&log), &other, NOW);
        assert!(matches!(
            refused,
            Err(JoinFailed::NotAllowed(NotAnswered::Another))
        ));
    }
    // Nor once the invite ran out.
    let shown = waiting(zoe("Zoe"), INVITE, Some(zoes_random()));
    let late = admit(&client, &kept, sealed(&log), &shown, NOW + 10_000);
    assert!(matches!(
        late,
        Err(JoinFailed::NotAllowed(NotAnswered::NotOpen))
    ));
    assert!(host.seen().is_empty());
    // A host that answers anything but a confirmation decides nothing.
    let done = json!({ "frame": "reply", "document": { "reply": "done" } });
    host.then(opens(1, done));
    let odd = admit(&client, &kept, sealed(&log), &shown, NOW);
    assert!(matches!(odd, Err(JoinFailed::Unexpected)));
    let kept = kept_again(&member);
    assert!(kept
        .joined()
        .invites
        .answered_by(&zoe("Zoe").principal, NOW)
        .is_some());
    let confirmed =
        json!({ "frame": "reply", "document": { "reply": "confirmed", "leftOut": [] } });
    host.then(opens(2, confirmed));
    let reply = admit(&client, &kept, sealed(&log), &shown, NOW).unwrap();
    assert_eq!(
        reply,
        Reply::Confirmed {
            left_out: Vec::new()
        }
    );
    assert!(matches!(sent(&host), Command::ConfirmMember { .. }));
    let decided = kept_again(&member);
    let [own] = decided
        .joined()
        .invites
        .iter()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(own.state, InviteState::Decided);
}

#[test]
fn a_refusal_turns_away_whom_the_record_answered_and_decides_its_invite() {
    let member = member();
    let kept = with_invite(&member);
    let host = TestHost::new(&member.organizations, []);
    let client = client(&member, &host);
    let log = led_by(&member);
    let zoe_id = zoe("Zoe").principal;
    // Someone the record did not answer is not turned away from here.
    let refused = refuse(&client, &kept, sealed(&log), &zoe_id, NOW);
    assert!(matches!(
        refused,
        Err(JoinFailed::NotAllowed(NotAnswered::NotOpen))
    ));
    assert!(host.seen().is_empty());
    let (kept, answered) = member
        .organizations
        .update_invites(&kept, |invites| {
            invites.answer(&waiting(zoe("Zoe"), INVITE, None), Random::new([5; 32]))
        })
        .unwrap();
    answered.unwrap();
    let done = json!({ "frame": "reply", "document": { "reply": "done" } });
    host.then(opens(1, done));
    assert_eq!(
        refuse(&client, &kept, sealed(&log), &zoe_id, NOW).unwrap(),
        Reply::Done
    );
    let Command::RefuseJoin { principal } = sent(&host) else {
        panic!("a refusal");
    };
    assert_eq!(principal, zoe_id);
    let decided = kept_again(&member);
    let [own] = decided
        .joined()
        .invites
        .iter()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(own.state, InviteState::Decided);
}

/// A host that holds the invite's seed lists a join of its own under the id
/// it then gives Zoe: her app must never get an answer over her commitment
/// that her code can't match (4.7 rule 1, 5.6).
#[test]
fn an_answer_is_given_again_only_for_the_join_the_record_kept() {
    let member = member();
    let kept = with_invite(&member);
    let done = || {
        opens(
            1,
            json!({ "frame": "reply", "document": { "reply": "done" } }),
        )
    };
    let host = TestHost::new(&member.organizations, [done()]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let first = waiting(zoe("Zoe"), INVITE, None);
    answer(&client, &kept, &log, &[], &first, NOW).unwrap();
    let Command::AnswerJoin { answer: given, .. } = sent(&host) else {
        panic!("an answer");
    };
    let kept = kept_again(&member);
    // Another join under the same id: other keys, or the same request with
    // another commitment.
    let mut other_keys = zoe("Zoe");
    other_keys.person_key = test_key(40);
    other_keys.device_key = test_key(42);
    let mut recommitted = waiting(zoe("Zoe"), INVITE, None);
    recommitted.commitment = Commitment::new([1; 32]);
    for other in [waiting(other_keys, INVITE, None), recommitted] {
        assert!(matches!(
            answer(&client, &kept, &log, &[], &other, NOW),
            Err(JoinFailed::NotAllowed(NotAnswered::Another))
        ));
    }
    assert!(host.seen().is_empty());
    // The join it kept is answered again exactly as before.
    host.then(done());
    answer(&client, &kept, &log, &[], &first, NOW).unwrap();
    let Command::AnswerJoin { answer: again, .. } = sent(&host) else {
        panic!("an answer");
    };
    assert_eq!(again, given);
}

/// Whatever could keep the invite from being kept or its link from being
/// used is refused before the person is asked, and nothing goes out.
#[test]
fn an_invite_that_could_not_be_kept_or_used_is_refused_before_the_prompt() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    let client = client(&member, &host);
    let log = led_by(&member);
    let draft = || InviteDraft {
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: Vec::new(),
        expires_at_ms: NOW + 10_000,
    };
    let (full, ()) = member
        .organizations
        .update_invites(&member.kept, |invites| {
            for at in 0..MAX_INVITES {
                let invite = OwnInvite {
                    id: InviteId::new(format!("inv-{at}")).unwrap(),
                    key: test_key(u8::try_from(at).unwrap()),
                    ..open_invite()
                };
                invites.add(invite, NOW).unwrap();
            }
        })
        .unwrap();
    let made = invite(&client, &full, sealed(&log), "Theo", draft(), NOW);
    assert!(matches!(made, Err(JoinFailed::NotKept(NotKept::Full))));
    let many = InviteDraft {
        conversations: (0..=MAX_INVITE_CONVERSATIONS)
            .map(|at| ResourceId::new(format!("c-{at}")).unwrap())
            .collect(),
        ..draft()
    };
    let made = invite(&client, &member.kept, sealed(&log), "Theo", many, NOW);
    assert!(matches!(
        made,
        Err(JoinFailed::Draft("invite.conversations"))
    ));
    // An inviter whose name no link could carry.
    let made = invite(&client, &member.kept, sealed(&log), "", draft(), NOW);
    assert!(matches!(made, Err(JoinFailed::Draft("invite.link"))));
    assert!(host.seen().is_empty());
}

/// A record kept before the workspace's name was names it by its id in the
/// link, and the invite's seed is in the link only, never in the record.
#[test]
fn an_invite_s_seed_is_in_its_link_and_nowhere_in_the_record() {
    let member = member();
    let invited =
        json!({ "frame": "reply", "document": { "reply": "invited", "invite": "inv-1" } });
    let host = TestHost::new(&member.organizations, [opens(1, invited)]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let draft = InviteDraft {
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: Vec::new(),
        expires_at_ms: NOW + 10_000,
    };
    let unnamed = SealedState {
        name: "",
        log: &log,
    };
    let made = invite(&client, &member.kept, unnamed, "Theo", draft, NOW).unwrap();
    let link = InviteLink::read(&invite_link::unwrap(&made.link).unwrap()).unwrap();
    assert_eq!(link.organization_name, organization().as_str());
    let seed: String = link
        .invite_key
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let record = serde_json::to_string(kept_again(&member).joined()).unwrap();
    assert!(record.contains("inv-1"));
    assert!(!record.contains(&seed));
}

fn done() -> serde_json::Value {
    json!({ "frame": "reply", "document": { "reply": "done" } })
}

/// 4.7 rule 1 is asked where the answer is made, not only beside it: a join
/// it does not allow is answered by nothing, and nothing is kept.
#[test]
fn an_answer_is_made_only_for_a_join_rule_one_allows() {
    let member = member();
    let kept = with_invite(&member);
    let host = TestHost::new(&member.organizations, []);
    let client = client(&member, &host);
    let log = led_by(&member);
    let forged = waiting(zoe("Zoe"), OTHER, None);
    assert!(matches!(
        answer(&client, &kept, &log, &[], &forged, NOW),
        Err(JoinFailed::NotAllowed(NotAnswered::Request))
    ));
    // A name the admit prompt could not show uses up no invite.
    let unshown = waiting(zoe("Zo\u{202e}e"), INVITE, None);
    assert!(matches!(
        answer(&client, &kept, &log, &[], &unshown, NOW),
        Err(JoinFailed::NotAllowed(NotAnswered::Name))
    ));
    assert!(host.seen().is_empty());
    let kept = kept_again(&member);
    assert_eq!(
        kept.joined().invites.iter().next().unwrap().state,
        InviteState::Open
    );
}

/// A window that read the record before another answered it draws no second
/// random: the record is asked again under its write.
#[test]
fn a_stale_copy_of_the_record_draws_no_second_random() {
    let member = member();
    let stale = with_invite(&member);
    let host = TestHost::new(&member.organizations, [opens(1, done())]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let join = waiting(zoe("Zoe"), INVITE, None);
    answer(&client, &stale, &log, &[], &join, NOW).unwrap();
    let _ = host.seen();
    let zoe_id = &join.request.statement.principal;
    let kept = kept_again(&member);
    let random = answered(&kept, &invite_id(), zoe_id, NOW).unwrap().random;
    assert!(matches!(
        answer(&client, &stale, &log, &[], &join, NOW),
        Err(JoinFailed::NotAllowed(NotAnswered::NotOpen))
    ));
    assert!(host.seen().is_empty());
    let kept = kept_again(&member);
    assert_eq!(
        answered(&kept, &invite_id(), zoe_id, NOW).unwrap().random,
        random
    );
}

/// Someone this app answered joins with that invite: a join of theirs under
/// another of its invites is not answered.
#[test]
fn someone_answered_is_not_answered_under_another_invite() {
    let member = member();
    let kept = with_invite(&member);
    let second = OwnInvite {
        id: InviteId::new("inv-2").unwrap(),
        key: test_key(34),
        ..open_invite()
    };
    let (kept, added) = member
        .organizations
        .update_invites(&kept, |invites| invites.add(second, NOW))
        .unwrap();
    added.unwrap();
    let host = TestHost::new(&member.organizations, [opens(1, done())]);
    let client = client(&member, &host);
    let log = led_by(&member);
    answer(
        &client,
        &kept,
        &log,
        &[],
        &waiting(zoe("Zoe"), INVITE, None),
        NOW,
    )
    .unwrap();
    let kept = kept_again(&member);
    let mut elsewhere = waiting(zoe("Zoe"), 34, None);
    elsewhere.invite = InviteId::new("inv-2").unwrap();
    let _ = host.seen();
    assert!(matches!(
        answer(&client, &kept, &log, &[], &elsewhere, NOW),
        Err(JoinFailed::NotAllowed(NotAnswered::Another))
    ));
    assert!(host.seen().is_empty());
}

fn joiner_named(id: &str) -> Joiner {
    Joiner {
        principal: PrincipalId::new(id).unwrap(),
        ..zoe("Zoe")
    }
}

fn pending_page(joins: Vec<PendingJoin>, next: Option<&str>) -> serde_json::Value {
    answer_frame(Answer::PendingJoins(PendingJoinsPage {
        joins,
        withdrawable: None,
        next: next.map(|next| PrincipalId::new(next).unwrap()),
    }))
}

/// The waiting joins are read page by page to the end, each joiner once,
/// and a host that sends the reading back stops it.
#[test]
fn waiting_joins_are_read_to_the_end_each_once() {
    let member = member();
    let a = waiting(joiner_named("prn-a"), INVITE, None);
    let b = waiting(joiner_named("prn-b"), INVITE, None);
    let c = waiting(joiner_named("prn-c"), INVITE, None);
    let host = TestHost::new(
        &member.organizations,
        [
            opens(1, pending_page(vec![a.clone(), b.clone()], Some("prn-b"))),
            opens(2, pending_page(vec![b.clone(), c.clone()], Some("prn-a"))),
        ],
    );
    let client = client(&member, &host);
    let read = pending(&client, &member.kept).unwrap();
    let principals: Vec<_> = read
        .iter()
        .map(|join| join.request.statement.principal.as_str())
        .collect();
    assert_eq!(principals, ["prn-a", "prn-b", "prn-c"]);
    let after: Vec<Option<String>> = host
        .seen()
        .iter()
        .map(|seen| {
            let frame: ToHost<Query> = serde_json::from_slice(&seen.frames[0]).unwrap();
            match frame {
                ToHost::Query {
                    document: Query::PendingJoins { after, .. },
                    ..
                } => after.map(|after| after.as_str().to_owned()),
                other => panic!("{other:?}"),
            }
        })
        .collect();
    assert_eq!(after, [None, Some("prn-b".to_owned())]);
}

/// A window's reads send each answer the host took once in this process.
#[test]
fn each_answer_the_host_took_is_sent_once() {
    let member = member();
    let kept = with_invite(&member);
    let host = TestHost::new(&member.organizations, [opens(1, done())]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let answers = Sent::default();
    let joins = [waiting(zoe("Zoe"), INVITE, None)];
    answer_all(&client, &kept, &log, &[], &joins, &answers, NOW).unwrap();
    assert!(matches!(sent(&host), Command::AnswerJoin { .. }));
    let kept = kept_again(&member);
    answer_all(&client, &kept, &log, &[], &joins, &answers, NOW).unwrap();
    assert!(host.seen().is_empty());
}

/// What this app keeps that can't be written stops the answers and is told,
/// not passed over as a join it may not answer.
#[cfg(unix)]
#[test]
fn a_record_that_can_t_keep_an_answer_is_told() {
    let member = member();
    let kept = with_invite(&member);
    let host = TestHost::new(&member.organizations, []);
    let client = client(&member, &host);
    let log = led_by(&member);
    let answers = Sent::default();
    let second = OwnInvite {
        id: InviteId::new("inv-2").unwrap(),
        key: test_key(34),
        ..open_invite()
    };
    let (kept, added) = member
        .organizations
        .update_invites(&kept, |invites| invites.add(second, NOW))
        .unwrap();
    added.unwrap();
    let mut yan = waiting(joiner_named("prn-yan"), 34, None);
    yan.invite = InviteId::new("inv-2").unwrap();
    let Some(_read_only) = saves_fail(&member) else {
        return;
    };
    let told = answer_all(&client, &kept, &log, &[], &[yan], &answers, NOW);
    assert!(matches!(
        told,
        Err(Failed {
            error: ClientError::Record(_),
            ..
        })
    ));
    assert!(host.seen().is_empty());
}

/// A test device, which keeps its keys in a plain file and has no system
/// prompt, shows in the window the number its prompt would show, once her
/// random opened her commitment; never before, and never for a random that
/// opens nothing.
#[test]
fn a_test_device_shows_the_number_its_prompt_would_once_her_random_opens_the_join() {
    let member = member();
    let kept = with_invite(&member);
    let (kept, answered) = member
        .organizations
        .update_invites(&kept, |invites| {
            invites.answer(&waiting(zoe("Zoe"), INVITE, None), Random::new([5; 32]))
        })
        .unwrap();
    answered.unwrap();
    let principal = zoe("Zoe").principal;
    let answered = super::answered(&kept, &invite_id(), &principal, NOW).unwrap();
    let before = waiting(zoe("Zoe"), INVITE, None);
    assert_eq!(test_code(&kept, &answered, &before), None);
    let wrong = waiting(zoe("Zoe"), INVITE, Some(Random::new([8; 32])));
    assert_eq!(test_code(&kept, &answered, &wrong), None);
    // Nor for a join the host lists as another than the one answered, even
    // with her random: under another invite, or with another commitment.
    let mut elsewhere = waiting(zoe("Zoe"), INVITE, Some(zoes_random()));
    elsewhere.invite = InviteId::new("inv-2").unwrap();
    let mut recommitted = waiting(zoe("Zoe"), INVITE, Some(zoes_random()));
    recommitted.commitment = Commitment::new([1; 32]);
    for other in [elsewhere, recommitted] {
        assert_eq!(test_code(&kept, &answered, &other), None);
    }
    let shown = waiting(zoe("Zoe"), INVITE, Some(zoes_random()));
    let code = test_code(&kept, &answered, &shown).expect("a test device shows it");
    // The number the admission's prompt is made with, from the same keys.
    let joined = kept.joined();
    let host = host_fingerprint(&joined.host.fingerprint).unwrap();
    let prompt = answered.admitted(zoes_random()).unwrap().code(
        zoes_random(),
        &host,
        &joined.organization,
        &joined.root_key,
    );
    assert_eq!(Some(code), prompt);
}

/// Only a test device's keystore shows a join's number in a window: a device
/// the system binds its keys to shows it in its prompt alone, and one that
/// cannot be asked, or that names a class this build does not know, nowhere.
#[test]
fn only_a_test_device_shows_a_join_s_number_in_a_window() {
    let class = |name: &str| KeystoreClass::new(name).unwrap();
    assert!(shows_numbers(&class("file")));
    for other in ["os_bound", "os_unbound", "smart_card"] {
        assert!(!shows_numbers(&class(other)), "{other}");
    }
}
