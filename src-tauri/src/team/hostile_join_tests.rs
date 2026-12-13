//! What somebody between two people gains from a join (#1435; contract D0 5.6):
//! a host that holds the link, and whoever changed the link on its way. In each
//! case the person who joins is never shown a number that the owner hears as
//! right.

use std::sync::{Arc, Mutex};

use dure_hub_client::invite_link;
use dure_team::host::PendingJoin;
use dure_team::id::OrgId;
use dure_team::identity::{JoinerKeys, MemberDevice, Random, Signed};
use dure_team::invite_link::InviteLink;
use serde_json::{json, Value};

use super::core_host::CoreHost;
use super::hostile_host_tests::{device, Device, Forger};
use super::join::{self, JoinState, Stage, Stopped};
use super::join_record::Sent;
use super::test_flows::{admit, answer, found, invite, until, Joins};
use super::{lock, now_ms};

/// How often a waiting app looks in a test that says it finds nothing.
const LOOKS: usize = 20;

/// Ada, who founded Harbor at a host, and the link she made for Theo.
struct Invited {
    host: CoreHost,
    ada: Device,
    organization: OrgId,
    link: String,
}

fn invited() -> Invited {
    let host = CoreHost::start("org-harbor");
    let ada = device();
    let organization = found(&ada.client, &host);
    let link = invite(&ada.client, &organization, Vec::new());
    Invited {
        host,
        ada,
        organization,
        link,
    }
}

fn read_link(link: &str) -> InviteLink {
    InviteLink::read(&invite_link::unwrap(link).unwrap()).unwrap()
}

/// The host holds the link, so it can sign a join of its own making with the
/// invite's key. It shows Ada's app its own keys in place of Theo's, and passes
/// Ada's answer on to Theo. Her answer is over the host's keys, so Theo's app
/// takes it for none: he is never shown a number to read to her.
#[test]
fn a_host_that_puts_its_own_keys_in_a_waiting_join_gets_no_number_out_of_theo() {
    let Invited {
        host,
        ada,
        organization,
        link,
    } = invited();
    let theo = device();
    let joins = Joins::start(&theo.client, &link, "Theo");

    let mut mallory = Forger::default();
    let invite_key = mallory.holding(*read_link(&link).invite_key.as_bytes());
    let keys = JoinerKeys {
        invite_key,
        person_key: mallory.holding([67; 32]),
        device_key: mallory.holding([68; 32]),
        random: Random::new([7; 32]),
    };
    let of = organization.clone();
    let forged = move |mut join: PendingJoin, revealed: bool| {
        let mut joiner = join.request.statement.clone();
        joiner.person_key = keys.person_key;
        joiner.device_key = keys.device_key;
        let own = MemberDevice {
            device_key: keys.device_key,
            ..join.device_certificate.statement.clone()
        };
        join.device_certificate = Signed::sign(own, &of, &mallory, &keys.person_key).unwrap();
        join.request = Signed::sign(joiner, &of, &mallory, &invite_key).unwrap();
        join.commitment = keys.commitment();
        join.random = revealed.then_some(keys.random);
        join
    };
    let answered: Arc<Mutex<Option<Value>>> = Arc::default();
    let given = Arc::clone(&answered);
    host.tells(move |asked, honestly| {
        let mut frame;
        match (asked.reads(), asked.does()) {
            // Ada's app reads who waits: the host's own join, which shows what
            // it committed to as soon as Ada's app has answered.
            (Some("pending_joins"), _) => {
                frame = honestly();
                let revealed = lock(&given).is_some();
                for join in frame
                    .pointer_mut("/document/with/joins")
                    .and_then(Value::as_array_mut)
                    .unwrap()
                {
                    let theirs = serde_json::from_value(join.clone()).unwrap();
                    *join = json!(forged(theirs, revealed));
                }
            }
            // It keeps her answer, which the core would refuse.
            (_, Some("answer_join")) => {
                *lock(&given) = Some(asked.frame["document"]["answer"].clone());
                frame = json!({ "frame": "reply", "document": { "reply": "done" } });
            }
            // And tells Theo's app that this is what Ada answered him.
            (Some("hello"), _) => {
                frame = honestly();
                let hello = frame["document"]["with"].as_object_mut().unwrap();
                if let (Some(answer), true) = (&*lock(&given), hello["you"]["standing"] != "active")
                {
                    hello.insert("join".into(), json!({ "answer": answer }));
                }
            }
            _ => frame = honestly(),
        }
        vec![frame]
    });

    let sent = Sent::default();
    until("Ada's app answers the join it is shown", || {
        answer(&ada.client, &organization, &sent)?;
        lock(&answered).is_some().then_some(())
    });
    for _ in 0..LOOKS {
        let _ = joins.step(&theo.client);
        assert!(joins.code(&theo.client).is_none(), "Theo is shown a number");
        assert!(
            !joins.revealed(&theo.client),
            "and his app keeps its random"
        );
    }
    let record = theo.client.organizations.find_joining(&joins.id).unwrap();
    assert!(matches!(record.joining().stage, Stage::Named { .. }));
}

/// A link joins once. A host that refuses what Theo's app shows it can't have
/// him run the join again to try another number.
#[test]
fn a_join_the_host_spoils_is_not_run_again() {
    let Invited {
        host,
        ada,
        organization,
        link,
    } = invited();
    let theo = device();
    let joins = Joins::start(&theo.client, &link, "Theo");
    host.tells(|asked, honestly| match asked.does() {
        Some("reveal_join") => vec![super::core_host::refused(&json!({ "refused": "frozen" }))],
        _ => vec![honestly()],
    });
    let sent = Sent::default();
    until("Ada's app answers Theo's join", || {
        answer(&ada.client, &organization, &sent)?.then_some(())
    });
    until("Theo's app holds the answer", || {
        joins.step(&theo.client)?;
        joins.code(&theo.client)
    });
    assert!(!joins.revealed(&theo.client));
    assert!(
        admit(&ada.client, &organization).is_none(),
        "nobody to admit"
    );

    let again = join::start(
        &theo.client,
        &join::Hub,
        &JoinState::default(),
        &link,
        "Theo",
        now_ms(),
    );
    assert!(matches!(again, Err(Stopped::App(_))), "{:?}", again.err());
}

/// Whoever changed the root key in the link gets no further than the host's
/// first frame: the inviter it names does not stand under that key.
#[test]
fn a_link_with_another_root_key_ends_before_any_number() {
    let invited = invited();
    let theo = device();
    let mut link = read_link(&invited.link);
    link.root_key = Forger::default().holding([69; 32]);
    let link = invite_link::wrap(&link.written());
    let started = join::start(
        &theo.client,
        &join::Hub,
        &JoinState::default(),
        &link,
        "Theo",
        now_ms(),
    );
    assert!(started.is_err());
    let joining = theo.client.organizations.joinings().unwrap();
    assert!(
        joining
            .iter()
            .all(|record| record.joining().code().is_none()),
        "Theo is shown no number"
    );
    let none = theo.client.organizations.find(&invited.organization);
    assert!(none.unwrap().is_none());
}

/// Mallory sends Theo a link to a host of her own that looks like Harbor, and
/// joins the real Harbor as "Theo" with the link she took. Both joins run to the
/// end and Theo is shown a number. It is not the one in Ada's prompt, so what he
/// reads to her does not match.
#[test]
fn a_link_to_somebody_elses_host_gives_the_two_people_different_numbers() {
    let real = invited();
    let false_host = CoreHost::start("org-harbor");
    let false_ada = device();
    let false_harbor = found(&false_ada.client, &false_host);
    let changed = invite(&false_ada.client, &false_harbor, Vec::new());
    assert_eq!(real.organization, false_harbor, "the same name and id");

    let (theo, mallory) = (device(), device());
    let theos = Joins::start(&theo.client, &changed, "Theo");
    let mallorys = Joins::start(&mallory.client, &real.link, "Theo");
    for (owner, organization, joiner, joins) in [
        (&false_ada, &false_harbor, &theo, &theos),
        (&real.ada, &real.organization, &mallory, &mallorys),
    ] {
        let sent = Sent::default();
        until("the owner's app answers", || {
            answer(&owner.client, organization, &sent)?.then_some(())
        });
        until("the joiner's app shows a number", || {
            joins.step(&joiner.client)?;
            joins.revealed(&joiner.client).then_some(())
        });
    }
    let theo_reads = theos.code(&theo.client).unwrap();
    let (_, adas_prompt) = until("Ada's prompt shows a number", || {
        admit(&real.ada.client, &real.organization)
    });
    assert_eq!(Some(adas_prompt), mallorys.code(&mallory.client));
    assert_ne!(theo_reads, adas_prompt);
}
