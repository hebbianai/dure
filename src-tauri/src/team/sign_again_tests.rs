//! Signing again the person's own changes a host that went back lost
//! (`sign_again.rs`, PR 4 of #1402), on a host that answers from a log.

use dure_team::identity::{Change, Departed, LogEntry, Member, PublicKey};

use super::super::client::{quit, DeviceClient};
use super::super::log_host::{Asked, LogHost};
use super::super::membership::Reading;
use super::super::pending::fresh_client_id;
use super::super::presence::{PresenceError, RESTORES_ASKED, RESTORE_ANSWER};
use super::super::test_host::{principal, Organization, THEO};
use super::{SignedAgain, Unsigned};

fn on(organization: &Organization, host: &LogHost) -> DeviceClient {
    DeviceClient::with_calls(
        organization.member.organizations.clone(),
        Box::new(host.clone()),
    )
}

/// The next entry after `log`'s newest, signed by Theo, this device's person.
fn by_theo(organization: &Organization, log: &[LogEntry], change: Change) -> LogEntry {
    let newest = log.last().unwrap();
    let head = dure_team::identity::LogHead {
        seq: newest.statement.seq,
        hash: newest.hash(organization.id()).unwrap(),
    };
    organization.signed_by(
        &organization.member.keys,
        *organization.member.keys.person(),
        head,
        change,
    )
}

fn someone(id: &str, handle: &str, key: u8) -> Member {
    Member {
        principal: principal(id),
        person_key: PublicKey::from_bytes([key; 32]).unwrap(),
        role: dure_team::id::RoleName::new("organization.member").unwrap(),
        handle: dure_team::id::Handle::new(handle).unwrap(),
        display_name: handle.to_uppercase(),
    }
}

/// Theo, an owner, admitted Zed and removed Quinn; the host was restored to
/// a copy where Ada admitted Yan instead. Returns the organization, the host
/// and Theo's app, which follows the host's history now.
fn theo_s_changes_set_aside() -> (Organization, LogHost, DeviceClient) {
    set_aside_after(|organization, common| {
        let quinn = PublicKey::from_bytes([61; 32]).unwrap();
        let admitted = by_theo(
            organization,
            common,
            Change::Member {
                by: principal(THEO),
                member: someone("prn-zed", "zed", 62),
            },
        );
        let ours = [common.to_vec(), vec![admitted.clone()]].concat();
        let removed = by_theo(
            organization,
            &ours,
            Change::Removal {
                by: principal(THEO),
                departed: Departed {
                    principal: principal("prn-quinn"),
                    person_key: quinn,
                    at_ms: 1,
                },
            },
        );
        vec![admitted, removed]
    })
}

/// Theo's own `changes`, signed after Quinn was let in, set aside when the
/// host was restored to a copy where Ada admitted Yan instead.
fn set_aside_after(
    changes: impl FnOnce(&Organization, &[LogEntry]) -> Vec<LogEntry>,
) -> (Organization, LogHost, DeviceClient) {
    let mut organization = Organization::with_theo_as("organization.owner");
    let quinn = someone("prn-quinn", "quinn", 61);
    organization.certify(
        "prn-quinn",
        quinn.person_key,
        "organization.member",
        "quinn",
    );
    let common = organization.log.clone();
    let ours = [common.clone(), changes(&organization, &common)].concat();
    organization.log = ours.clone();
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &ours, 50);
    assert!(matches!(
        on(&organization, &host).follow(&kept),
        Ok(Reading::Read { .. })
    ));
    // Restored from a copy where Ada admitted Yan after the common entries.
    let yan = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        dure_team::identity::LogHead {
            seq: common.last().unwrap().statement.seq,
            hash: common.last().unwrap().hash(organization.id()).unwrap(),
        },
        Change::Member {
            by: principal(super::super::test_host::OWNER),
            member: someone("prn-yan", "yan", 63),
        },
    );
    let theirs = [common, vec![yan]].concat();
    host.put_back(&theirs);
    quit(&organization.member.organizations);
    let app = on(&organization, &host);
    assert!(matches!(app.follow(&kept), Ok(Reading::Read { .. })));
    (organization, host, app)
}

fn fresh() -> impl FnMut() -> Result<dure_team::id::ClientId, super::super::client::Failed> {
    || fresh_client_id().map_err(super::super::client::Failed::from)
}

/// The person's own changes go back to the host as new entries of its log,
/// the removal first, each once; signing again then finds nothing left.
#[test]
fn an_owner_signs_their_own_changes_again_on_the_history_the_host_took() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let kept = &organization.member.kept;
    let before = host.log().len();
    let _ = host.changes();
    assert_eq!(
        app.sign_again(kept, &mut fresh()).ok(),
        Some(SignedAgain::Done { signed: 2 })
    );
    let log = host.log();
    assert_eq!(log.len(), before + 2);
    let signed: Vec<_> = log[before..]
        .iter()
        .map(|entry| match &entry.statement.change {
            Change::Removal { departed, .. } => format!("remove {}", departed.principal.as_str()),
            Change::Member { member, .. } => format!("admit {}", member.principal.as_str()),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(signed, ["remove prn-quinn", "admit prn-zed"]);
    assert_eq!(
        host.changes(),
        [
            Asked::Extend(before as u64 + 1),
            Asked::Extend(before as u64 + 2)
        ]
    );
    assert_eq!(
        app.sign_again(kept, &mut fresh()).ok(),
        Some(SignedAgain::Unsigned {
            signed: 0,
            why: Unsigned::Nothing
        })
    );
    assert!(host.changes().is_empty());
}

fn asked() -> Vec<Result<String, PresenceError>> {
    RESTORES_ASKED.with(|asked| std::mem::take(&mut *asked.borrow_mut()))
}

/// One prompt lists at most ten changes: eleven take two, every one named.
#[test]
fn eleven_changes_take_two_prompts_each_naming_all_it_signs() {
    let (organization, host, app) = set_aside_after(|organization, common| {
        let mut log = common.to_vec();
        for nth in 0..11u8 {
            let entry = by_theo(
                organization,
                &log,
                Change::Member {
                    by: principal(THEO),
                    member: someone(&format!("prn-p{nth}"), &format!("p{nth}"), 70 + nth),
                },
            );
            log.push(entry);
        }
        log[common.len()..].to_vec()
    });
    let _ = asked();
    assert_eq!(
        app.sign_again(&organization.member.kept, &mut fresh()).ok(),
        Some(SignedAgain::Done { signed: 11 })
    );
    let prompts = asked();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    let first = prompts[0].as_ref().unwrap();
    assert!(
        (0..10).all(|nth| first.contains(&format!("@p{nth} "))),
        "{first}"
    );
    assert!(prompts[1].as_ref().unwrap().contains("@p10 "));
    assert_eq!(host.changes().len(), 11);
}

/// A prompt the person turns down signs nothing.
#[test]
fn a_prompt_turned_down_signs_nothing() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let _ = (asked(), host.changes());
    RESTORE_ANSWER.with(|answer| answer.set(Some(PresenceError::Cancelled)));
    assert!(app
        .sign_again(&organization.member.kept, &mut fresh())
        .is_err());
    assert_eq!(asked().len(), 1);
    assert!(host.changes().is_empty());
}

/// The host's log moved after the batch was worked out: its first change is
/// refused, and what is left is worked out again and asked about anew. The
/// person never signs under a prompt about something else.
#[test]
fn a_log_that_moved_is_asked_about_anew() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let _ = (asked(), host.changes());
    // Ada admits Una on the host after the reading and the read of what it
    // keeps beside its log, before anything is sent.
    let elsewhere = host.clone();
    let una = {
        let log = host.log();
        organization.signed_by(
            &organization.owner.1,
            *organization.owner.1.person(),
            dure_team::identity::LogHead {
                seq: log.last().unwrap().statement.seq,
                hash: log.last().unwrap().hash(organization.id()).unwrap(),
            },
            Change::Member {
                by: principal(super::super::test_host::OWNER),
                member: someone("prn-una", "una", 64),
            },
        )
    };
    let later = host.clone();
    host.after_next_query(move || {
        later.after_next_query(move || {
            let log = elsewhere.log();
            elsewhere.put_back(&[log, vec![una]].concat());
        })
    });
    assert_eq!(
        app.sign_again(&organization.member.kept, &mut fresh()).ok(),
        Some(SignedAgain::Done { signed: 2 })
    );
    let prompts = asked();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert_eq!(prompts[0], prompts[1]);
    let log = host.log();
    assert!(log.iter().any(|entry| matches!(&entry.statement.change, Change::Member { member, .. } if member.principal == principal("prn-una"))));
    assert_eq!(host.changes().len(), 3, "the refused one, then both");
}

/// The review of PR 4, 2: a host that says more follow beside its log and
/// serves none leaves what is beside it unread, and nothing is signed: a
/// removal there could make a change wrong.
#[test]
fn nothing_is_signed_while_what_is_beside_the_log_is_not_all_read() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let _ = (asked(), host.changes());
    host.cut_beside();
    assert_eq!(
        app.sign_again(&organization.member.kept, &mut fresh()).ok(),
        Some(SignedAgain::Unsigned {
            signed: 0,
            why: Unsigned::Unread
        })
    );
    assert!(asked().is_empty());
    assert!(host.changes().is_empty());
}

/// The review of PR 4, 8: a host that answers done and keeps nothing gets
/// the batch once, and the person is not asked about it round after round.
#[test]
fn a_host_that_keeps_nothing_is_given_a_batch_once() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let _ = (asked(), host.changes());
    host.keep_nothing();
    assert_eq!(
        app.sign_again(&organization.member.kept, &mut fresh()).ok(),
        Some(SignedAgain::Moved { signed: 0 })
    );
    assert_eq!(asked().len(), 1);
    assert_eq!(host.changes().len(), 2);
}

/// The review of PR 4, 5: an admission to a role this build has no prompt
/// words for is never signed, and the rest is.
#[test]
fn an_admission_to_an_unknown_role_is_left_out_and_the_rest_signed() {
    let (organization, host, app) = set_aside_after(|organization, common| {
        let zed = by_theo(
            organization,
            common,
            Change::Member {
                by: principal(THEO),
                member: someone("prn-zed", "zed", 62),
            },
        );
        let mut odd = someone("prn-odd", "odd", 66);
        odd.role = dure_team::id::RoleName::new("organization.auditor").unwrap();
        let log = [common.to_vec(), vec![zed.clone()]].concat();
        let odd = by_theo(
            organization,
            &log,
            Change::Member {
                by: principal(THEO),
                member: odd,
            },
        );
        vec![zed, odd]
    });
    let _ = (asked(), host.changes());
    assert_eq!(
        app.sign_again(&organization.member.kept, &mut fresh()).ok(),
        Some(SignedAgain::Done { signed: 1 })
    );
    let prompts = asked();
    assert_eq!(prompts.len(), 1);
    let words = prompts[0].as_ref().unwrap();
    assert!(words.contains("@zed") && !words.contains("@odd"), "{words}");
}

/// The lead's review of #1904, 2: a host that keeps only one entry of each
/// batch is not asked about the rest again by the same press: one prompt, and
/// what it kept is said.
#[test]
fn a_host_that_keeps_part_of_a_batch_is_asked_once() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let _ = (asked(), host.changes());
    host.keep_first_only();
    assert_eq!(
        app.sign_again(&organization.member.kept, &mut fresh()).ok(),
        Some(SignedAgain::Moved { signed: 1 })
    );
    assert_eq!(asked().len(), 1);
}

/// The lead's review of #1904, 3: stopped partway, it says what went before
/// it stopped, as a reading finds it, and why.
#[test]
fn stopped_partway_it_says_what_was_signed() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let _ = (asked(), host.changes());
    host.refuse_extend_after(1, dure_team::host::Refusal::KeyInUse);
    let stopped = app
        .sign_again(&organization.member.kept, &mut fresh())
        .unwrap_err();
    assert_eq!(stopped.signed, 1);
    assert!(
        matches!(
            stopped.failed.error,
            super::super::client::ClientError::Refused(_)
        ),
        "{:?}",
        stopped.failed
    );
}

/// The lead's review of #1904: a batch too long for one prompt to show whole
/// takes more prompts, and each names exactly what is signed under it.
#[test]
fn changes_too_long_for_one_prompt_take_more_each_naming_all_it_signs() {
    let handle = |nth: u8| format!("p{nth}{}", "x".repeat(29));
    let (organization, host, app) = set_aside_after(|organization, common| {
        let mut log = common.to_vec();
        for nth in 0..6u8 {
            let mut member = someone(&format!("prn-p{nth}"), &handle(nth), 70 + nth);
            member.display_name = format!("{nth} A Very Long Display Name For Person {nth}");
            let entry = by_theo(
                organization,
                &log,
                Change::Member {
                    by: principal(THEO),
                    member,
                },
            );
            log.push(entry);
        }
        log[common.len()..].to_vec()
    });
    let _ = asked();
    let before = host.log().len();
    assert_eq!(
        app.sign_again(&organization.member.kept, &mut fresh()).ok(),
        Some(SignedAgain::Done { signed: 6 })
    );
    let prompts: Vec<String> = asked().into_iter().map(Result::unwrap).collect();
    assert!(prompts.len() >= 2, "{prompts:?}");
    let log = host.log();
    let mut signed = log[before..].iter();
    for prompt in &prompts {
        let named = (0..6).filter(|nth| prompt.contains(&handle(*nth))).count();
        assert!(named >= 1, "{prompt}");
        // What the host took next is what this prompt named.
        for _ in 0..named {
            let given = signed.next().unwrap();
            let Change::Member { member, .. } = &given.statement.change else {
                panic!("{given:?}")
            };
            assert!(prompt.contains(member.handle.as_str()), "{prompt}");
        }
    }
    assert!(signed.next().is_none());
}
