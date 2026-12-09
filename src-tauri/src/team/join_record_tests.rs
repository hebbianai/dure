use dure_team::frame::ToHost;
use dure_team::host::{Command, PendingJoin, Reply};
use dure_team::id::{DeviceId, DeviceKind, Handle, InviteId, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::{
    Change, Entry, IdentityKeys, JoinerKeys, KeyUnavailable, LogHead, Member as LogMember,
    MembershipLog, Random, Signature, Signed, SigningInput,
};
use dure_team::invite_link::InviteLink;
use dure_team::names::role;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

use super::super::keys::{test_key, verify};
use super::super::management::SealedState;
use super::super::record::tests::stopping_at;
use super::super::record::Kept;
use super::super::test_host::{client, member, opens, Member, TestHost};
use super::*;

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
    let answers = |join: &PendingJoin, now_ms| {
        invites.may_answer(join, &organization(), &log, &member.keys, now_ms)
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
    // Someone the log has, by id or by key.
    let mut theo = zoe("Zoe");
    theo.principal = member.kept.joined().principal.clone();
    let theo = waiting(theo, INVITE, None);
    assert_eq!(answers(&theo, NOW), Err(NotAnswered::Known));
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
    let answered = invites.answered(&invite_id(), zoe_id).expect("answered");
    assert_eq!(answered.random, random);
    // Only what opens her commitment admits her, with the invite's role.
    assert!(answered.admitted(Random::new([8; 32])).is_none());
    let admitted = answered.admitted(zoes_random()).expect("admitted");
    assert_eq!(admitted.random, random);
    assert_eq!(admitted.role.as_str(), role::ORGANIZATION_MEMBER);
    // Nobody else's.
    let someone = PrincipalId::new("prn-someone").unwrap();
    assert!(invites.answered(&invite_id(), &someone).is_none());
    invites.decide(&invite_id());
    assert!(invites.answered(&invite_id(), zoe_id).is_none());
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
    assert_eq!(invites.add(one_more, later), Ok(()));
    assert_eq!(invites.iter().count(), 1);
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
    answer(&client, &kept, &log, &join, NOW).unwrap();
    let kept = kept_again(&member);
    let zoe_id = &join.request.statement.principal;
    let random = kept
        .joined()
        .invites
        .answered(&invite_id(), zoe_id)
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
    answer(&client, &kept, &log, &join, NOW).unwrap();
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
        let _ = answer(&client, &kept, &log, &join, NOW);
    }));
    assert!(host.seen().is_empty());
    let zoe_id = join.request.statement.principal.clone();
    let open = kept_again(&member);
    assert!(open
        .joined()
        .invites
        .answered(&invite_id(), &zoe_id)
        .is_none());
    // Stopped once the write happened: nothing sent, and the random kept is
    // the one that goes out next.
    assert!(stopping_at("committed", || {
        let _ = answer(&client, &open, &log, &join, NOW);
    }));
    assert!(host.seen().is_empty());
    let kept = kept_again(&member);
    let random = kept
        .joined()
        .invites
        .answered(&invite_id(), &zoe_id)
        .expect("kept")
        .random;
    host.then(opens(
        1,
        json!({ "frame": "reply", "document": { "reply": "done" } }),
    ));
    answer(&client, &kept, &log, &join, NOW).unwrap();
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
    let refused = admit(&client, &kept, sealed(&log), &wrong);
    assert!(matches!(refused, Err(JoinFailed::NotAllowed(_))));
    assert!(host.seen().is_empty());
    let confirmed =
        json!({ "frame": "reply", "document": { "reply": "confirmed", "leftOut": [] } });
    host.then(opens(1, confirmed));
    let shown = waiting(zoe("Zoe"), INVITE, Some(zoes_random()));
    let reply = admit(&client, &kept, sealed(&log), &shown).unwrap();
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
fn a_refusal_decides_the_invite() {
    let member = member();
    let kept = with_invite(&member);
    let done = json!({ "frame": "reply", "document": { "reply": "done" } });
    let host = TestHost::new(&member.organizations, [opens(1, done)]);
    let client = client(&member, &host);
    let log = led_by(&member);
    let join = waiting(zoe("Zoe"), INVITE, None);
    assert_eq!(
        refuse(&client, &kept, sealed(&log), &join).unwrap(),
        Reply::Done
    );
    assert!(matches!(sent(&host), Command::RefuseJoin { .. }));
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
