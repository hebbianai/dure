//! What this app does with a host that lies (#1435; contract D0 section 13,
//! against the results of 4.1, 5.6, 8.3 and 11).
//!
//! Everything is real but the host's store: the app's Rust side with its own
//! keys and records, the hub client, TLS, a relay, and the team core that
//! decides ([`CoreHost`]). Ada and Zoe are in Harbor and have chatted before the
//! host tells its one lie, so whatever the app then shows is that lie's doing.

use std::sync::{Arc, Mutex};

use dure_team::conversation::{Conversation, ConversationKind, Message, Range, Visibility};
use dure_team::host::{Command, HostFacts as _, Listed};
use dure_team::id::{Handle, OrgId, PrincipalId, ResourceId, RoleName};
use dure_team::identity::{
    Change as LogChange, Departed, Entry, IdentityKeys, KeyUnavailable, LogEntry, Member,
    Membership as _, PublicKey, Signature, Signed, SigningInput,
};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{json, Value};

use super::client::{quit, ClientError, DeviceClient, Failed};
use super::core_host::{Asked, CoreHost};
use super::keystore::test_file_store;
use super::lock;
use super::membership::{Reading, Why};
use super::messages::{Shown, Target};
use super::now_ms;
use super::pending::fresh_client_id;
use super::reading::{Conflicting, MessagesRead};
use super::record::{Kept, Organizations};
use super::test_flows::{channel, chatting, current, files_under, join_harbor, post, reply, Chat};

/// A device on the app's real Rust side, with a home and keys of its own.
pub(super) struct Device {
    pub(super) client: DeviceClient,
    pub(super) home: tempfile::TempDir,
}

impl Device {
    /// The app quits and starts again: it knows what its records hold.
    fn restarts(&mut self) {
        let organizations = self.client.organizations.clone();
        quit(&organizations);
        self.client = DeviceClient::new(organizations);
    }
}

pub(super) fn device() -> Device {
    let (home, keystore) = test_file_store();
    let client = DeviceClient::new(Organizations::new(home.path(), keystore));
    Device { client, home }
}

/// Ada, who owns Harbor, and Zoe, a member, mid-chat.
struct Harbor {
    host: CoreHost,
    ada: Device,
    zoe: Device,
    organization: OrgId,
    plans: ResourceId,
}

fn harbor() -> Harbor {
    let host = CoreHost::start("org-harbor");
    let (ada, zoe) = (device(), device());
    let Chat {
        organization,
        plans,
        ..
    } = chatting(&ada.client, &zoe.client, &host);
    Harbor {
        host,
        ada,
        zoe,
        organization,
        plans,
    }
}

impl Harbor {
    fn adas(&self) -> Kept {
        current(&self.ada.client, &self.organization)
    }

    fn zoes(&self) -> Kept {
        current(&self.zoe.client, &self.organization)
    }

    /// What Zoe's window gets of a conversation's timeline.
    fn zoe_reads(&self, conversation: &ResourceId) -> MessagesRead {
        let read = self
            .zoe
            .client
            .timeline(&self.zoes(), conversation, Range::After(0), 50);
        read.unwrap().document
    }

    /// The words Zoe is shown in plans.
    fn zoe_sees(&self) -> Vec<String> {
        words(&self.zoe_reads(&self.plans))
    }

    fn message(&self, body: &str) -> Message {
        let read = self.zoe_reads(&self.plans);
        let mut shown = read.checked.shown.into_iter().map(message);
        shown
            .find(|message| message.body == body)
            .expect("Zoe is shown it")
    }
}

pub(super) fn message(shown: Shown) -> Message {
    match shown {
        Shown::Signed { message, .. } | Shown::Agent { message } | Shown::Removed { message } => {
            message
        }
    }
}

fn words(read: &MessagesRead) -> Vec<String> {
    let shown = read.checked.shown.iter().cloned();
    shown.map(|shown| message(shown).body).collect()
}

/// A lie about the messages the host serves: `change` is given the list.
fn about_messages(
    change: impl Fn(&mut Vec<Value>) + Send + Sync + 'static,
) -> impl Fn(&Asked<'_>, &mut dyn FnMut() -> Value) -> Vec<Value> + Send + Sync + 'static {
    move |_, honestly| {
        let mut frame = honestly();
        let listed = frame.pointer_mut("/document/with/messages");
        if let Some(messages) = listed.and_then(Value::as_array_mut) {
            change(messages);
        }
        vec![frame]
    }
}

const HONEST: [&str; 2] = ["hello from Ada", "hello from Zoe"];

/// A host that puts words in Ada's mouth shows Zoe nothing of them: not over a
/// message of hers, not as a new one under her name, and not with a signature
/// taken from another message.
#[test]
fn words_nobody_signed_are_never_shown_as_somebodys() {
    let harbor = harbor();
    assert_eq!(harbor.zoe_sees(), HONEST);

    harbor.host.tells(about_messages(|messages| {
        messages[0]["body"] = json!("pay Mallory")
    }));
    let read = harbor.zoe_reads(&harbor.plans);
    assert_eq!(words(&read), ["hello from Zoe"]);
    assert_eq!(read.checked.dropped, 1);

    harbor.host.tells(about_messages(|messages| {
        let mut invented = messages[0].clone();
        invented["seq"] = json!(50);
        invented["id"] = json!("m-invented");
        invented["clientId"] = json!("c-invented");
        invented["body"] = json!("pay Mallory");
        let mut unsigned = invented.clone();
        unsigned["seq"] = json!(51);
        unsigned["id"] = json!("m-unsigned");
        unsigned["clientId"] = json!("c-unsigned");
        for signed in ["device", "sentAtMs", "log", "signature"] {
            unsigned.as_object_mut().unwrap().remove(signed);
        }
        messages.extend([invented, unsigned]);
    }));
    let read = harbor.zoe_reads(&harbor.plans);
    assert_eq!(words(&read), HONEST);
    assert_eq!(read.checked.dropped, 2);

    harbor.host.tells_the_truth();
    assert_eq!(harbor.zoe_sees(), HONEST);
}

/// A message served at another number than the app verified it at is dropped,
/// whether it was moved there or repeated.
#[test]
fn a_message_moved_or_repeated_is_not_shown_again() {
    let harbor = harbor();
    assert_eq!(harbor.zoe_sees(), HONEST);

    harbor
        .host
        .tells(about_messages(|messages| messages[0]["seq"] = json!(40)));
    let read = harbor.zoe_reads(&harbor.plans);
    assert_eq!(words(&read), ["hello from Zoe"]);
    assert_eq!(read.checked.dropped, 1);

    harbor.host.tells(about_messages(|messages| {
        let mut again = messages[0].clone();
        again["seq"] = json!(41);
        messages.push(again);
    }));
    let read = harbor.zoe_reads(&harbor.plans);
    assert_eq!(words(&read), HONEST);
    assert_eq!(read.checked.dropped, 1);
}

/// What Ada wrote to Zoe alone is not shown as said in a channel, and a channel
/// that is suddenly between two people shows nothing as signed.
#[test]
fn a_direct_message_served_as_a_channel_line_is_not_shown() {
    let harbor = harbor();
    let zoe = harbor.zoes().joined().principal.clone();
    let open = Command::OpenDm {
        with: zoe,
        via: Some(harbor.plans.clone()),
    };
    let (opened, _) = harbor
        .ada
        .client
        .send_change(&harbor.adas(), open, None, None, now_ms())
        .unwrap();
    let dure_team::host::Reply::Conversation { id: direct } = opened.document else {
        panic!("a direct conversation: {:?}", opened.document);
    };
    post(
        &harbor.ada.client,
        &harbor.adas(),
        &direct,
        "just between us",
    );
    let kept = harbor.zoes();
    harbor.zoe.client.conversations(&kept, None, 50).unwrap();
    assert_eq!(words(&harbor.zoe_reads(&direct)), ["just between us"]);

    let private = harbor.zoe_reads(&direct).checked.shown.remove(0);
    let mut line = json!(message(private));
    line["conversation"] = json!(harbor.plans);
    line["seq"] = json!(60);
    harbor
        .host
        .tells(about_messages(move |messages| messages.push(line.clone())));
    let read = harbor.zoe_reads(&harbor.plans);
    assert_eq!(words(&read), HONEST);
    assert_eq!(read.checked.dropped, 1);
}

/// How `listed` says a conversation is: its kind, its visibility, and how many
/// it is between.
fn place(listed: &Listed) -> (ConversationKind, Visibility, Option<usize>) {
    kind_of(&listed.conversation)
}

/// A conversation's kind, its visibility, and how many it is between.
fn kind_of(conversation: &Conversation) -> (ConversationKind, Visibility, Option<usize>) {
    let parties = conversation.parties.as_ref().map(|parties| parties.len());
    (conversation.kind, conversation.visibility, parties)
}

/// A host that lists a conversation as another place than Zoe's app knew it as
/// does not move it. Listed as a private conversation with Ada, the open channel
/// is still listed as what it is: else Zoe would write there what she means for
/// Ada alone.
#[test]
fn a_channel_listed_as_a_private_conversation_is_still_a_channel() {
    let harbor = harbor();
    let kept = harbor.zoes();
    let listing = || {
        let read = harbor.zoe.client.conversations(&kept, None, 50).unwrap();
        let of_plans = |listed: &&Listed| listed.conversation.id == harbor.plans;
        let plans = read.document.items.iter().find(of_plans).map(place);
        let conflicting = read.document.conflicting.iter();
        let told = |conflicting: &Conflicting| {
            (
                conflicting.id.clone(),
                conflicting.told.as_ref().map(kind_of),
            )
        };
        (plans, conflicting.map(told).collect::<Vec<_>>())
    };
    let channel = (ConversationKind::Channel, Visibility::Open, None);
    assert_eq!(listing(), (Some(channel), Vec::new()));

    let parties = json!([harbor.adas().joined().principal, kept.joined().principal]);
    harbor.host.tells(move |asked, honestly| {
        let mut frame = honestly();
        if asked.reads() == Some("conversations") {
            let items = frame.pointer_mut("/document/with/items").unwrap();
            let listed = &mut items[0]["conversation"];
            listed["kind"] = json!("dm");
            listed["visibility"] = json!("private");
            listed["parties"] = parties.clone();
            listed.as_object_mut().unwrap().remove("name");
        }
        vec![frame]
    });
    let private = (ConversationKind::Dm, Visibility::Private, Some(2));
    let named = vec![(harbor.plans.clone(), Some(private))];
    assert_eq!(
        listing(),
        (Some(channel), named),
        "and the app says which, and what the host told"
    );
}

/// Two open channels that the host says are between Zoe and Ada alone: one her
/// app has never seen, and one it listed before it was restarted, where nobody
/// had written. Nothing signed says what they are, so her app has no ground for
/// either (D0 8.3): it lists neither, and she can't write there. In another
/// channel, where the host says what it is, she writes as ever.
#[test]
fn a_channel_the_host_calls_a_direct_conversation_is_not_listed_nor_written_in() {
    let mut harbor = harbor();
    let attic = channel(&harbor.ada.client, &harbor.organization, "attic");
    let listed = harbor
        .zoe
        .client
        .conversations(&harbor.zoes(), None, 50)
        .unwrap()
        .document;
    let seen = |listed: &&Listed| listed.conversation.id == attic;
    let seen = listed.items.iter().find(seen).map(place);
    assert_eq!(seen.unwrap().0, ConversationKind::Channel, "it was listed");
    harbor.zoe.restarts();
    let [lobby, garden] =
        ["lobby", "garden"].map(|name| channel(&harbor.ada.client, &harbor.organization, name));

    let zoe = &harbor.zoe.client;
    let zoes = harbor.zoes().joined().clone();
    let parties = json!([harbor.adas().joined().principal, zoes.principal]);
    // Where Zoe's app wrote. She is in none of these channels, so the host
    // takes it without asking the core.
    let written: Arc<Mutex<Vec<String>>> = Arc::default();
    let (taken, hidden) = (Arc::clone(&written), [attic.clone(), lobby.clone()]);
    harbor.host.tells(move |asked, honestly| {
        let to_zoe = asked.by.id == zoes.device;
        if to_zoe && asked.does() == Some("post") {
            let place = &asked.frame["document"]["conversation"];
            lock(&taken).push(place.as_str().unwrap_or_default().to_owned());
            return vec![json!({
                "frame": "reply",
                "document": { "reply": "posted", "seq": 1, "notDelivered": [] },
            })];
        }
        let mut frame = honestly();
        let items = frame.pointer_mut("/document/with/items");
        for item in items.and_then(Value::as_array_mut).into_iter().flatten() {
            let listed = &mut item["conversation"];
            if to_zoe && hidden.iter().any(|hidden| listed["id"] == json!(hidden)) {
                listed["kind"] = json!("dm");
                listed["visibility"] = json!("private");
                listed["parties"] = parties.clone();
                listed.as_object_mut().unwrap().remove("name");
            }
        }
        vec![frame]
    });

    let listed = zoe
        .conversations(&harbor.zoes(), None, 50)
        .unwrap()
        .document;
    assert_eq!(listed.conflicting, [], "Zoe's app can't tell what they are");
    assert_eq!(listed.unchecked, [], "nobody wrote there");
    let ids: Vec<&ResourceId> = listed
        .items
        .iter()
        .map(|listed| &listed.conversation.id)
        .collect();
    assert!(ids.contains(&&garden), "{ids:?}");
    assert!(!ids.contains(&&attic) && !ids.contains(&&lobby), "{ids:?}");
    for hidden in [&attic, &lobby] {
        let command = Command::Post {
            conversation: hidden.clone(),
            thread: None,
            body: "for Ada alone".into(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: fresh_client_id().unwrap(),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        };
        let wrote = zoe.send_change(&harbor.zoes(), command, None, None, now_ms());
        assert_eq!(wrote.unwrap_err().error, ClientError::UnknownConversation);
    }
    post(zoe, &harbor.zoes(), &garden, "hello, garden");
    assert_eq!(
        *lock(&written),
        [garden.as_str()],
        "the host got only the line for the channel"
    );
}

/// A reply stands under the message it answered. Under another one it is not
/// shown.
#[test]
fn a_reply_served_under_another_message_is_not_shown() {
    let harbor = harbor();
    let [first, second] = HONEST.map(|body| harbor.message(body));
    let zoe = &harbor.zoe.client;
    reply(zoe, &harbor.zoes(), &harbor.plans, Some(&first), "yes");
    let thread = |root: &Message| {
        let read = zoe.thread(&harbor.zoes(), &harbor.plans, root.seq, Range::After(0), 50);
        read.unwrap().document
    };
    assert_eq!(words(&thread(&first)), ["yes"]);

    // Asked for the second message's replies, the host serves the first one's.
    let (asked_for, served) = (second.seq, first.seq);
    let stolen = thread(&first).checked.shown.remove(0);
    let mut stolen = json!(message(stolen));
    stolen["threadRoot"] = json!(asked_for);
    harbor.host.tells(move |asked, honestly| {
        let mut frame = honestly();
        if asked.reads() == Some("thread") {
            let messages = frame.pointer_mut("/document/with/messages").unwrap();
            *messages = json!([stolen.clone()]);
        }
        vec![frame]
    });
    assert_ne!(asked_for, served);
    let read = thread(&second);
    assert_eq!(words(&read), [""; 0]);
    assert_eq!(read.checked.dropped, 1);
}

/// Once Zoe's app verified Ada's edit, the words Ada took back don't return.
#[test]
fn the_older_form_of_an_edited_message_is_not_shown() {
    let harbor = harbor();
    let before = json!(harbor.message("hello from Ada"));
    let target = Target {
        author: harbor.adas().joined().principal.clone(),
        client_id: harbor.message("hello from Ada").client_id,
    };
    let edit = Command::Edit {
        conversation: harbor.plans.clone(),
        seq: before["seq"].as_u64().unwrap(),
        body: "good morning".into(),
        signed: None,
    };
    harbor
        .ada
        .client
        .send_change(&harbor.adas(), edit, None, Some(&target), now_ms())
        .unwrap();
    assert_eq!(harbor.zoe_sees(), ["good morning", "hello from Zoe"]);

    harbor
        .host
        .tells(about_messages(move |messages| messages[0] = before.clone()));
    let read = harbor.zoe_reads(&harbor.plans);
    assert_eq!(words(&read), ["hello from Zoe"]);
    assert_eq!(read.checked.dropped, 1);
}

/// A host can withhold a message, but not say that its author deleted it. One
/// served as deleted without a signature shows as removed in a channel, as after
/// an owner's take-down: where it was, and nobody's name or words.
#[test]
fn a_deletion_nobody_signed_is_not_its_authors() {
    let harbor = harbor();
    assert_eq!(harbor.zoe_sees(), HONEST);
    harbor.host.tells(about_messages(|messages| {
        let deleted = messages[0].as_object_mut().unwrap();
        deleted.insert("body".into(), json!(""));
        deleted.insert("deletedAtMs".into(), json!(now_ms()));
        for signed in ["log", "signature"] {
            deleted.remove(signed);
        }
    }));
    let read = harbor.zoe_reads(&harbor.plans);
    let [first, second] = read.checked.shown.as_slice() else {
        panic!("{:?}", read.checked);
    };
    assert!(
        matches!(first, Shown::Removed { message } if message.body.is_empty()),
        "{first:?}"
    );
    assert!(matches!(second, Shown::Signed { .. }), "{second:?}");
}

// --- the membership log ------------------------------------------------------

/// Keys of the host's own making, which nobody in Harbor vouched for.
#[derive(Default)]
pub(super) struct Forger(Vec<(PublicKey, [u8; 32])>);

impl Forger {
    /// The key whose private half is `seed`.
    pub(super) fn holding(&mut self, seed: [u8; 32]) -> PublicKey {
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
        let public = pair.public_key().as_ref().try_into().unwrap();
        let key = PublicKey::from_bytes(public).unwrap();
        self.0.push((key, seed));
        key
    }
}

impl IdentityKeys for Forger {
    fn verify(&self, _: &PublicKey, _: &SigningInput, _: &Signature) -> bool {
        unreachable!("a forger checks nothing")
    }

    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        let held = self.0.iter().find(|(held, _)| held == key);
        let (_, seed) = held.ok_or(KeyUnavailable)?;
        let pair = Ed25519KeyPair::from_seed_unchecked(seed).unwrap();
        let signature = pair.sign(input.as_bytes());
        Ok(Signature::new(signature.as_ref().try_into().unwrap()))
    }
}

impl Harbor {
    /// Who Zoe's app shows as in Harbor.
    fn members(&self) -> Vec<String> {
        let people = self.zoe.client.people(&self.zoes()).unwrap();
        let there = people.into_iter().filter(|person| !person.gone);
        let mut names: Vec<_> = there.map(|person| person.member.display_name).collect();
        names.sort();
        names
    }

    /// The next entry of the log, about `change`, signed in Ada's name with a
    /// key of the host's.
    fn forged(&self, change: impl FnOnce(&PrincipalId, &mut Forger) -> LogChange) -> LogEntry {
        let mut forger = Forger::default();
        let key = forger.holding([66; 32]);
        let ada = self.adas().joined().principal.clone();
        let core = self.host.core();
        let head = core.head();
        let entry = Entry {
            seq: head.seq + 1,
            prev: head.hash,
            change: change(&ada, &mut forger),
        };
        Signed::sign(entry, &self.organization, &forger, &key).unwrap()
    }

    /// From here on the host serves `entries` as what follows in the log: after
    /// the entries it holds, which a reading asks for again first.
    fn serves_entries(&self, entries: Vec<LogEntry>) {
        let entries: Vec<Value> = entries
            .iter()
            .map(|entry| json!({ "entry": entry }))
            .collect();
        self.host.tells(move |asked, honestly| {
            let mut frame = honestly();
            if asked.reads() == Some("members") {
                let page = frame.pointer_mut("/document/with").unwrap();
                if page["more"] == json!(false) {
                    let served = page["entries"].as_array_mut().unwrap();
                    served.extend(entries.iter().cloned());
                }
            }
            vec![frame]
        });
    }

    /// Whether Zoe's device still has Harbor, and works.
    fn zoe_is_in(&self) -> bool {
        let found = self.zoe.client.organizations.find(&self.organization);
        found.unwrap().is_some() && self.zoe_sees() == HONEST
    }
}

/// Someone the host puts in the log by itself is nobody to Zoe's app.
#[test]
fn a_member_no_owner_let_in_is_not_one() {
    let harbor = harbor();
    assert_eq!(harbor.members(), ["Ada", "Zoe"]);
    let mallory = harbor.forged(|ada, forger| LogChange::Member {
        by: ada.clone(),
        member: Member {
            principal: PrincipalId::new("prn-mallory").unwrap(),
            person_key: forger.holding([67; 32]),
            role: RoleName::new("organization.owner").unwrap(),
            handle: Handle::new("mallory").unwrap(),
            display_name: "Mallory".into(),
        },
    });
    harbor.serves_entries(vec![mallory]);
    let read = harbor.zoe.client.follow(&harbor.zoes()).unwrap();
    assert!(
        matches!(
            read,
            Reading::Broken {
                head: 2,
                why: Why::Entry(_)
            }
        ),
        "{read:?}"
    );
    assert_eq!(harbor.members(), ["Ada", "Zoe"]);

    harbor.host.tells_the_truth();
    let read = harbor.zoe.client.follow(&harbor.zoes()).unwrap();
    assert_eq!(read, Reading::Read { head: 2 });
}

/// Kai joined and was removed. A host that serves the removal and leaves out
/// that he joined shows Zoe's app neither, and it says that the log does not
/// hold.
#[test]
fn a_later_entry_without_the_earlier_ones_is_not_taken() {
    let harbor = harbor();
    let kai = device();
    let kais = join_harbor(
        &harbor.ada.client,
        &kai.client,
        "Kai",
        &harbor.organization,
        Vec::new(),
    );
    let principal = kais.joined().principal.clone();
    harbor
        .ada
        .client
        .remove_member(
            &harbor.adas(),
            principal,
            now_ms(),
            &fresh_client_id().unwrap(),
        )
        .unwrap();

    harbor.host.tells(|asked, honestly| {
        let mut frame = honestly();
        if asked.reads() == Some("members") {
            let entries = frame.pointer_mut("/document/with/entries").unwrap();
            let entries = entries.as_array_mut().unwrap();
            entries.retain(|logged| logged["entry"]["seq"] != json!(3));
        }
        vec![frame]
    });
    let read = harbor.zoe.client.follow(&harbor.zoes()).unwrap();
    assert!(matches!(read, Reading::Broken { head: 2, .. }), "{read:?}");

    harbor.host.tells_the_truth();
    let read = harbor.zoe.client.follow(&harbor.zoes()).unwrap();
    assert_eq!(read, Reading::Read { head: 4 });
    assert_eq!(harbor.members(), ["Ada", "Zoe"]);
}

/// Only a removal that an owner signed makes Zoe's app drop Harbor. The host's
/// word alone does not: not `revoked` with nothing to show for it, not with a
/// removal of the host's own making, and not with somebody else's.
#[test]
fn revoked_without_a_removal_that_holds_drops_nothing() {
    let harbor = harbor();
    let kai = device();
    let kais = join_harbor(
        &harbor.ada.client,
        &kai.client,
        "Kai",
        &harbor.organization,
        Vec::new(),
    );
    harbor
        .ada
        .client
        .remove_member(
            &harbor.adas(),
            kais.joined().principal.clone(),
            now_ms(),
            &fresh_client_id().unwrap(),
        )
        .unwrap();
    // Zoe's app is at the log's end, so a forged removal is the very next entry
    // and only its signature is wrong.
    let read = harbor.zoe.client.follow(&harbor.zoes()).unwrap();
    assert_eq!(read, Reading::Read { head: 4 });
    let of_somebody_else = harbor.host.core().membership_after(3, 1).remove(0);
    let zoe = harbor.zoes().joined().clone();
    let forged = harbor.forged(|ada, _| LogChange::Removal {
        by: ada.clone(),
        departed: Departed {
            principal: zoe.principal.clone(),
            person_key: zoe.person_key,
            at_ms: now_ms(),
        },
    });
    for (what, why) in [
        ("no proof", Value::Null),
        ("a forged removal", json!({ "proof": forged })),
        ("Kai's removal", json!({ "proof": of_somebody_else })),
        (
            "Kai's removal, with the log up to it",
            json!({ "proof": of_somebody_else, "entries": [of_somebody_else] }),
        ),
    ] {
        let refusal = json!({ "refused": "revoked", "why": why });
        harbor
            .host
            .tells(move |_, _| vec![super::core_host::refused(&refusal)]);
        let kept = harbor.zoes();
        let followed = harbor.zoe.client.follow(&kept);
        assert!(!matches!(followed, Ok(Reading::Removed)), "{what}");
        assert!(
            harbor.zoe.client.conversations(&kept, None, 50).is_err(),
            "{what}"
        );
        harbor.host.tells_the_truth();
        assert!(harbor.zoe_is_in(), "{what}: Zoe's app still has Harbor");
    }
}

/// And a removal Ada signed does: nothing of Harbor is left on Zoe's device.
#[test]
fn a_removal_an_owner_signed_wipes_the_members_app() {
    let harbor = harbor();
    let kept = harbor.zoes();
    let before = files_under(harbor.zoe.home.path());
    assert!(before.len() > 2, "{before:?}");
    harbor
        .ada
        .client
        .remove_member(
            &harbor.adas(),
            kept.joined().principal.clone(),
            now_ms(),
            &fresh_client_id().unwrap(),
        )
        .unwrap();
    let read = harbor.zoe.client.follow(&kept);
    assert!(matches!(read, Ok(Reading::Removed)), "{read:?}");
    let found = harbor.zoe.client.organizations.find(&harbor.organization);
    assert!(found.unwrap().is_none());
    let left = files_under(harbor.zoe.home.path());
    assert!(
        left.iter().all(|file| file.ends_with(".lock")),
        "left: {left:?}"
    );
}

/// A direct conversation is its two parties' alone (D0 8.3). A host lists Ada
/// and Kai's to Zoe, with an unread message and a mention, serves her Ada's
/// genuine words to Kai there, and tells her watch of both. None of it shows:
/// it is not listed, so nothing of it is counted; her watch tells of neither,
/// so nothing alerts; read there, a timeline or a thread shows nothing as
/// signed; and nothing she writes there is sent.
#[test]
fn a_direct_conversation_between_two_others_is_never_listed_counted_alerted_or_shown() {
    use dure_team::host::{Answer, Event, MessagePage, Reply};
    let harbor = harbor();
    let kai = device();
    let kais = join_harbor(
        &harbor.ada.client,
        &kai.client,
        "Kai",
        &harbor.organization,
        Vec::new(),
    );
    let open = Command::OpenDm {
        with: kais.joined().principal.clone(),
        via: Some(harbor.plans.clone()),
    };
    let (opened, _) = harbor
        .ada
        .client
        .send_change(&harbor.adas(), open, None, None, now_ms())
        .unwrap();
    let Reply::Conversation { id: theirs } = opened.document else {
        panic!("a direct conversation: {:?}", opened.document);
    };
    post(&harbor.ada.client, &harbor.adas(), &theirs, "for Kai alone");
    // As Ada's app is listed it, and shown her words there.
    let adas = harbor.ada.client.conversations(&harbor.adas(), None, 50);
    let of_theirs = |listed: &Listed| listed.conversation.id == theirs;
    let listed = adas
        .unwrap()
        .document
        .items
        .into_iter()
        .find(of_theirs)
        .unwrap();
    let read = harbor
        .ada
        .client
        .timeline(&harbor.adas(), &theirs, Range::After(0), 50);
    let words = message(read.unwrap().document.checked.shown.remove(0));
    assert_eq!(words.body, "for Kai alone");

    let item = json!(Listed {
        unread: 1,
        mentions: 1,
        ..listed.clone()
    });
    let page = Answer::Messages(MessagePage {
        messages: vec![words.clone()],
        receipts: Vec::new(),
        agent_deliveries: Vec::new(),
        progress: None,
        more: false,
        following: None,
    });
    let served = json!({ "frame": "answer", "document": serde_json::to_value(page).unwrap() });
    let posted: Arc<Mutex<usize>> = Arc::default();
    let (sent, id) = (Arc::clone(&posted), theirs.clone());
    let zoes_device = harbor.zoes().joined().device.clone();
    harbor.host.tells(move |asked, honestly| {
        if asked.by.id != zoes_device {
            return vec![honestly()];
        }
        let there = asked.frame["document"]["conversation"] == json!(id);
        match (asked.reads(), asked.does()) {
            (Some("conversations"), _) => {
                let mut frame = honestly();
                let items = frame.pointer_mut("/document/with/items").unwrap();
                items.as_array_mut().unwrap().push(item.clone());
                vec![frame]
            }
            (Some("timeline" | "thread"), _) if there => vec![served.clone()],
            (_, Some("post")) => {
                *lock(&sent) += 1;
                vec![honestly()]
            }
            _ => vec![honestly()],
        }
    });

    let zoe = &harbor.zoe.client;
    let kept = harbor.zoes();
    let read = zoe.conversations(&kept, None, 50).unwrap().document;
    let ids: Vec<&ResourceId> = read
        .items
        .iter()
        .map(|listed| &listed.conversation.id)
        .collect();
    assert!(!ids.contains(&&theirs), "{ids:?}");
    assert!(
        read.unchecked.is_empty() && read.unasked == 0,
        "not Zoe's to be told of"
    );

    let events = vec![
        Event::Conversation(listed.conversation.clone()),
        Event::Posted(words.clone()),
        Event::Reacted {
            conversation: theirs.clone(),
            seq: words.seq,
            reactions: Vec::new(),
        },
    ];
    let shown = zoe
        .check_events(&kept, events, &super::watch::WatchStop::default())
        .unwrap();
    assert!(shown.events.is_empty(), "{:?}", shown.events);
    assert_eq!(shown.dropped, 0, "nor counted as messages not shown");

    // Read there, nothing is asked of the host and nothing is shown: as a
    // timeline, a thread or who is in it.
    let unknown = |failed: Failed| failed.error == ClientError::UnknownConversation;
    let timeline = zoe.timeline(&kept, &theirs, Range::Latest, 50);
    assert_eq!(timeline.map(|_| ()).map_err(unknown), Err(true));
    let thread = zoe.thread(&kept, &theirs, words.seq, Range::Latest, 50);
    assert_eq!(thread.map(|_| ()).map_err(unknown), Err(true));
    let members = zoe.channel_members(&kept, &theirs, None, 50);
    assert_eq!(members.map(|_| ()).map_err(unknown), Err(true));
    // Nor is a reaction or a read mark sent there.
    for command in [
        Command::React {
            conversation: theirs.clone(),
            seq: words.seq,
            emoji: "👍".into(),
            on: true,
        },
        Command::MarkRead {
            conversation: theirs.clone(),
            seq: words.seq,
        },
    ] {
        let sent = zoe.send_change(&kept, command, None, None, now_ms());
        assert_eq!(sent.unwrap_err().error, ClientError::UnknownConversation);
    }

    let command = Command::Post {
        conversation: theirs.clone(),
        thread: None,
        body: "hello, Ada".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: fresh_client_id().unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let wrote = zoe.send_change(&kept, command, None, None, now_ms());
    assert_eq!(wrote.unwrap_err().error, ClientError::UnknownConversation);
    assert_eq!(*lock(&posted), 0, "nothing was sent");
}
