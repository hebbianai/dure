//! A paired connection to a real hub, with synthetic agents and process roots.
use super::*;
use crate::phone_hub::test_support::{Phone, phone_registry, relay, turn_on};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::secret::{
    Action, Header, Lifetime, Outgoing, Preview, ReadError, Refusal, Reply, Source, Submission,
    read_reply,
};
use tokio::sync::Barrier;

async fn paired() -> (TempDir, Arc<ServiceState>, Phone, String) {
    let (root, state) = backend().await;
    let state = Arc::new(state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    seed_native_owner(&state, LEAD, "lead-session", "lead-workspace").await;
    seed_native_owner(&state, OTHER, "other-session", "other-workspace").await;
    computer(&state);
    let conversation = offers::direct(&state, LEAD).await["conversation"]
        .as_str()
        .unwrap()
        .to_owned();
    turn_on(&state.phone_hub, &relay()).await;
    let phone = allow(&state).await;
    (root, state, phone, conversation)
}

async fn allow(state: &ServiceState) -> Phone {
    allow_named(state, "phone").await
}

async fn allow_named(state: &ServiceState, name: &str) -> Phone {
    let phone = Phone::pair_named(&state.phone_hub, name).await;
    phone.catalog().await;
    let registry = phone_registry(&state.phone_hub).await;
    assert!(
        registry
            .decide_answers(phone.field("deviceId"), true)
            .unwrap()
    );
    phone
}

fn inspect(conversation: &str, seq: Option<u64>) -> Header {
    Header::Inspect {
        conversation: conversation.into(),
        agent_id: LEAD.into(),
        seq,
        until: false,
    }
}

fn submit(conversation: &str, id: &str, action: Action) -> Header {
    Header::Give(Submission {
        submission_id: id.into(),
        conversation: conversation.into(),
        agent_id: LEAD.into(),
        action,
        lifetime: Lifetime::Once {},
    })
}

fn first(conversation: &str, label: &str) -> Header {
    submit(
        conversation,
        "same",
        Action::SendFirst {
            label: label.into(),
        },
    )
}

async fn send(phone: &Phone, header: Header, bytes: &'static [u8]) -> Reply {
    exchange(phone, header, bytes, || {}).await.unwrap()
}

async fn exchange(
    phone: &Phone,
    header: Header,
    bytes: &'static [u8],
    ready: impl FnOnce() + Send + 'static,
) -> Result<Reply, ReadError> {
    let phone = phone.clone();
    tokio::task::spawn_blocking(move || {
        let mut stream = phone.connect(HubRequest::SecretV1);
        // The test, or the hub at the request's deadline, ends the wait.
        stream.sock.set_read_timeout(Some(HANG_DEADLINE)).unwrap();
        assert!(matches!(read_reply(&mut stream), Ok(Reply::Ready {})));
        ready();
        Outgoing::new(&header, bytes)
            .unwrap()
            .send(&mut stream)
            .unwrap();
        read_reply(&mut stream)
    })
    .await
    .unwrap()
}

async fn call(phone: &Phone, header: Header) -> Reply {
    let bytes = if matches!(header, Header::Give(_)) {
        MARKER.as_bytes()
    } else {
        &[]
    };
    send(phone, header, bytes).await
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn secret_requests_leave_the_workspace_for_the_first_conversation() {
    use super::super::team_personal_phone_tests::personal_request;
    use dure_hub_protocol::personal::PersonalOutcome;

    let (_root, state) = backend().await;
    let state = Arc::new(state);
    computer(&state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    known_agent(&state, LEAD, "project-one").await;
    turn_on(&state.phone_hub, &relay()).await;
    let phone = allow(&state).await;
    let phones = personal_phones(&state).await;
    let empty = || {
        assert!(!phones.has_any());
        assert!(!state.home.join("team").join("personal").exists());
    };
    empty();
    assert!(matches!(
        call(&phone, Header::Notice {}).await,
        Reply::Notice { notice: None }
    ));
    empty();

    let missing = "cnv-missing";
    for request in [
        Header::Told {
            conversation: missing.into(),
            seq: 1,
        },
        inspect(missing, None),
        first(missing, "Publishing"),
        submit(missing, "answer", Action::Answer { seq: 1 }),
    ] {
        assert!(matches!(
            call(&phone, request).await,
            Reply::Refused {
                reason: Refusal::TargetUnavailable
            }
        ));
        empty();
    }
    let take = Header::TakeBack {
        conversation: missing.into(),
        seq: 1,
    };
    assert!(matches!(
        call(&phone, take).await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    empty();

    let send = async |command| match personal_request(&phone, command).await {
        PersonalOutcome::Result(value) => value,
        why => panic!("{why:?}"),
    };
    let opened = send(json!({ "do": "open", "agentId": LEAD })).await;
    assert!(phones.has_any());
    let posted = send(json!({
        "do": "post", "conversation": opened["conversation"], "body": "Hello", "clientId": "c-first",
    })).await;
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_previews_and_answers_only_its_holders_direct_card() {
    let (_root, state, phone, conversation) = paired().await;
    assert!(phone.catalog().await.personal.unwrap().secret_v1);
    let card = asked(&state).await;
    let seq = card["seq"].as_u64().unwrap();
    let wrong = Header::Inspect {
        conversation: conversation.clone(),
        agent_id: OTHER.into(),
        seq: Some(seq),
        until: false,
    };
    assert!(matches!(
        call(&phone, wrong).await,
        Reply::Refused {
            reason: Refusal::TargetUnavailable
        }
    ));
    assert!(
        matches!(call(&phone,inspect(&conversation,Some(seq))).await,Reply::Preview{
        card:Preview::Asked{command,folder,..},until:false,..} if command=="npm publish" && folder=="/work/site")
    );
    let answer = submit(&conversation, "one", Action::Answer { seq });
    let accepted = call(&phone, answer.clone()).await;
    assert!(matches!(&accepted,Reply::Accepted{seq:s,..} if *s==seq));
    assert!(call(&phone, answer.clone()).await == accepted);
    assert!(matches!(
        send(&phone, answer.clone(), b"alternate").await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    let status = secret(
        &state,
        None,
        json!({"schemaVersion":1,"held":{"conversation":conversation,"seq":seq}}),
    )
    .await
    .unwrap();
    assert_eq!(status["cards"][0]["phoneName"], "phone");
    let result = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(result["value"] == MARKER);
    assert!(matches!(
        call(&phone, answer).await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    assert!(matches!(
        call(&phone, inspect(&conversation, Some(seq))).await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_and_the_desktop_share_the_same_offer_and_take_back() {
    let (_root, state, phone, conversation) = paired().await;
    assert!(matches!(
        call(&phone, inspect(&conversation, None)).await,
        Reply::Preview {
            card: Preview::Offer {},
            until: false,
            ..
        }
    ));
    let request = first(&conversation, "Publishing");
    let accepted = call(&phone, request.clone()).await;
    let Reply::Accepted { seq, .. } = accepted else {
        panic!("offer refused")
    };
    assert!(call(&phone, request.clone()).await == accepted);
    assert!(matches!(
        call(&phone, first(&conversation, "different")).await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    let status = offers::send(
        &state,
        "read",
        json!({"schemaVersion":1,"offer":{"conversation":conversation,"seq":seq}}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(status["offer"]["source"], "phone");
    assert_eq!(status["offer"]["phoneName"], "phone");
    let read = call(&phone, inspect(&conversation, Some(seq))).await;
    assert!(
        matches!(read,Reply::Preview{card:Preview::Held{label,source:Source::Phone{name},deadline_ms:None, repeated:false},..} if label=="Publishing" && name=="phone")
    );
    let page = timeline(&state, &json!(conversation)).await;
    let page = serde_json::to_string(&page).unwrap();
    assert!(!page.contains(MARKER) && !page.contains("phoneName"));
    assert!(matches!(
        call(
            &phone,
            Header::TakeBack {
                conversation: conversation.clone(),
                seq
            }
        )
        .await,
        Reply::TakenBack {}
    ));
    assert!(matches!(
        call(&phone, request).await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    state.phone_hub.shutdown().await;
}

async fn change_permission(before_commit: bool, remove: bool) {
    let (_root, state, phone, conversation) = paired().await;
    let other = allow(&state).await;
    let registry = phone_registry(&state.phone_hub).await;
    let gate = Arc::new(Barrier::new(2));
    let holder = &state.phone_hub.secrets;
    if before_commit {
        holder.test().pause_give = Some(gate.clone());
    } else {
        holder.test().pause_install = Some(gate.clone());
    }
    let id = phone.field("deviceId").to_owned();
    let pending = first(&conversation, "Waiting");
    let seq = tokio::time::timeout(HANG_DEADLINE, async {
        let attempt = tokio::spawn(async move { call(&phone, pending).await });
        gate.wait().await;
        let parallel = first(&conversation, "Ongoing");
        let second = tokio::spawn(async move { call(&other, parallel).await });
        tokio::task::spawn_blocking(move || {
            if remove {
                assert!(registry.revoke(&id).unwrap().is_some())
            } else {
                assert!(registry.decide_answers(&id, false).unwrap())
            }
        })
        .await
        .unwrap();
        gate.wait().await;
        assert!(matches!(
            attempt.await.unwrap(),
            Reply::Refused {
                reason: Refusal::PermissionRequired
            }
        ));
        let Reply::Accepted { seq, .. } = second.await.unwrap() else {
            panic!("other phone did not finish")
        };
        seq
    })
    .await
    .expect("both writes and removal finish");
    let key = dure_team::id::ResourceId::new(conversation.clone()).unwrap();
    assert!(holder.holds(&key, seq));
    let page = timeline(&state, &json!(conversation)).await;
    let refused = page
        .iter()
        .find(|it| {
            it["body"]
                .as_str()
                .is_some_and(|body| body.contains("Waiting"))
        })
        .unwrap();
    assert!(!holder.holds(&key, refused["seq"].as_u64().unwrap()));
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn two_phones_and_removal_before_or_after_card_commit_finish_without_installing_for_the_removed_phone()
 {
    for (before, remove) in [(true, true), (false, true), (false, false)] {
        change_permission(before, remove).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_second_phone_can_reinspect_a_card_seen_before_installation() {
    let (_root, state, phone, conversation) = paired().await;
    let other = allow(&state).await;
    let gate = Arc::new(Barrier::new(2));
    state.phone_hub.secrets.test().pause_install = Some(gate.clone());
    let request = first(&conversation, "Pending");
    let attempt = tokio::spawn(async move { call(&phone, request).await });
    tokio::time::timeout(HANG_DEADLINE, gate.wait())
        .await
        .unwrap();
    let page = timeline(&state, &json!(conversation)).await;
    let seq = page.last().unwrap()["seq"].as_u64().unwrap();
    let read = inspect(&conversation, Some(seq));
    assert!(matches!(
        call(&other, read.clone()).await,
        Reply::Refused {
            reason: Refusal::TargetUnavailable
        }
    ));
    gate.wait().await;
    assert!(matches!(attempt.await.unwrap(),Reply::Accepted{seq:given,..} if given==seq));
    assert!(matches!(
        call(&other, read).await,
        Reply::Preview {
            card: Preview::Held { .. },
            ..
        }
    ));
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_session_that_stops_during_preparation_cannot_accept_a_give() {
    let (_root, state, phone, conversation) = paired().await;
    let gate = Arc::new(Barrier::new(2));
    let holder = &state.phone_hub.secrets;
    holder.test().pause_install = Some(gate.clone());
    let request = first(&conversation, "Pending");
    let attempt = tokio::spawn(async move { call(&phone, request).await });
    tokio::time::timeout(HANG_DEADLINE, gate.wait())
        .await
        .unwrap();
    holder.test().roots.remove(LEAD);
    gate.wait().await;
    assert!(matches!(
        attempt.await.unwrap(),
        Reply::Refused {
            reason: Refusal::TargetUnavailable
        }
    ));
    let page = timeline(&state, &json!(conversation)).await;
    let seq = page.last().unwrap()["seq"].as_u64().unwrap();
    assert!(!holder.holds(&dure_team::id::ResourceId::new(conversation).unwrap(), seq));
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_repeat_during_installation_waits_for_the_original_receipt() {
    let (_root, state, phone, conversation) = paired().await;
    let holder = &state.phone_hub.secrets;
    let seq = asked(&state).await["seq"].as_u64().unwrap();
    let answer = submit(&conversation, "answer", Action::Answer { seq });
    for (index, request) in [answer, first(&conversation, "Deploy")]
        .into_iter()
        .enumerate()
    {
        let gate = Arc::new(Barrier::new(2));
        holder.test().pause_install = Some(gate.clone());
        let original = request.clone();
        let from = phone.clone();
        let attempt = tokio::spawn(async move { call(&from, original).await });
        tokio::time::timeout(HANG_DEADLINE, gate.wait())
            .await
            .unwrap();
        assert!(matches!(
            exchange(&phone, request.clone(), MARKER.as_bytes(), || {}).await,
            Err(ReadError::Incomplete)
        ));
        gate.wait().await;
        let accepted = attempt.await.unwrap();
        assert!(matches!(accepted, Reply::Accepted { .. }));
        assert!(call(&phone, request).await == accepted);
        assert_eq!(holder.slot_count(), index + 1);
    }
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn retry_take_back_and_notices_check_permission_again_after_ready() {
    let (_root, state, phone, conversation) = paired().await;
    let request = first(&conversation, "Deploy");
    let accepted = call(&phone, request.clone()).await;
    let Reply::Accepted { seq, .. } = accepted else {
        panic!("offer refused")
    };
    let registry = phone_registry(&state.phone_hub).await;
    let take = Header::TakeBack {
        conversation: conversation.clone(),
        seq,
    };
    for (header, bytes) in [
        (request.clone(), MARKER.as_bytes()),
        (take, &[][..]),
        (Header::Notice {}, &[]),
        (
            Header::Told {
                conversation: conversation.clone(),
                seq,
            },
            &[],
        ),
    ] {
        let permission = registry.clone();
        let id = phone.field("deviceId").to_owned();
        let reply = exchange(&phone, header, bytes, move || {
            assert!(permission.decide_answers(&id, false).unwrap());
        })
        .await;
        assert!(matches!(
            reply,
            Ok(Reply::Refused {
                reason: Refusal::PermissionRequired
            })
        ));
        assert!(
            registry
                .decide_answers(phone.field("deviceId"), true)
                .unwrap()
        );
        assert!(call(&phone, request.clone()).await == accepted);
    }
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn answering_an_asked_card_checks_permission_at_installation() {
    let (_root, state, phone, conversation) = paired().await;
    let seq = asked(&state).await["seq"].as_u64().unwrap();
    let registry = phone_registry(&state.phone_hub).await;
    let id = phone.field("deviceId").to_owned();
    let gate = Arc::new(Barrier::new(2));
    let holder = &state.phone_hub.secrets;
    holder.test().pause_install = Some(gate.clone());
    let answer = submit(&conversation, "answer", Action::Answer { seq });
    let attempt = tokio::spawn(async move { call(&phone, answer).await });
    tokio::time::timeout(HANG_DEADLINE, gate.wait())
        .await
        .unwrap();
    assert!(registry.decide_answers(&id, false).unwrap());
    gate.wait().await;
    assert!(matches!(
        attempt.await.unwrap(),
        Reply::Refused {
            reason: Refusal::PermissionRequired
        }
    ));
    assert_eq!(holder.slot_count(), 0);
    state.phone_hub.shutdown().await;
}

/// Lets the deadline of the request that waits at a pause pass.
async fn deadline_passes() {
    clock_advances(PHONE_BUDGET).await;
}

// One thread, whose clock the test can move.
#[tokio::test]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_deadline_before_lookup_or_after_commit_frees_the_slot() {
    let (_root, state, phone, conversation) = paired().await;
    let holder = &state.phone_hub.secrets;
    let request = first(&conversation, "Deploy");
    let attempt = || {
        let (phone, request) = (phone.clone(), request.clone());
        tokio::spawn(async move { exchange(&phone, request, MARKER.as_bytes(), || {}).await })
    };
    holder.test().pause_lookup = Some(Arc::new(Barrier::new(2)));
    let looking_up = attempt();
    eventually(async || holder.test().pause_lookup.is_none())
        .await
        .expect("the request did not reach the lookup");
    deadline_passes().await;
    assert!(matches!(
        looking_up.await.unwrap(),
        Ok(Reply::Refused {
            reason: Refusal::TargetUnavailable
        })
    ));
    assert_eq!(holder.slot_count(), 0);
    holder.test().pause_install = Some(Arc::new(Barrier::new(2)));
    let installing = attempt();
    eventually(async || holder.test().pause_install.is_none())
        .await
        .expect("the request did not reach the installation");
    assert_eq!(holder.slot_count(), 1);
    deadline_passes().await;
    assert!(matches!(
        installing.await.unwrap(),
        Err(ReadError::Incomplete)
    ));
    assert_eq!(holder.slot_count(), 0);
    assert!(matches!(
        call(&phone, request).await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    let again = submit(
        &conversation,
        "new",
        Action::SendFirst {
            label: "Deploy".into(),
        },
    );
    assert!(matches!(call(&phone, again).await, Reply::Accepted { .. }));
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn an_acknowledgement_belongs_to_one_card_and_one_kind_of_submission() {
    let (_root, state, phone, conversation) = paired().await;
    let one = asked(&state).await["seq"].as_u64().unwrap();
    let other = secret(
        &state,
        Some(300),
        run(LEAD, "OTHER", "deploy", "/work/site"),
    )
    .await
    .unwrap();
    let two = other["asked"]["seq"].as_u64().unwrap();
    assert_ne!(one, two);
    let answer = submit(&conversation, "same", Action::Answer { seq: one });
    let accepted = call(&phone, answer.clone()).await;
    assert!(matches!(accepted, Reply::Accepted{seq,..} if seq==one));
    let offer = submit(
        &conversation,
        "post",
        Action::SendFirst {
            label: "Offer".into(),
        },
    );
    assert!(matches!(call(&phone, offer).await, Reply::Accepted { .. }));
    for request in [
        submit(&conversation, "same", Action::Answer { seq: two }),
        first(&conversation, "New"),
        submit(&conversation, "post", Action::Answer { seq: two }),
    ] {
        assert!(matches!(
            call(&phone, request).await,
            Reply::Refused {
                reason: Refusal::SettledCard
            }
        ));
    }
    assert!(call(&phone, answer).await == accepted);
    assert_eq!(state.phone_hub.secrets.slot_count(), 2);
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_names_are_one_visible_line_on_both_preview_and_card() {
    let (_root, state, _, conversation) = paired().await;
    for (raw, name) in [("Study 👨‍💻", "Study 👨💻"), ("\u{200d}\u{200b}", "Phone")] {
        let phone = allow_named(&state, raw).await;
        let Reply::Accepted { seq, .. } = call(&phone, first(&conversation, name)).await else {
            panic!("phone did not give")
        };
        assert!(
            matches!(call(&phone, inspect(&conversation,Some(seq))).await,
            Reply::Preview{card:Preview::Held{source:Source::Phone{name:shown},..},..} if shown==name)
        );
        let status = offers::send(
            &state,
            "read",
            json!({"schemaVersion":1,"offer":{"conversation":conversation,"seq":seq}}),
            None,
        )
        .await
        .unwrap();
        assert_eq!(status["offer"]["phoneName"], name);
    }
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_and_the_desktop_keep_their_own_receipts_in_either_order() {
    let (_root, state, phone, conversation) = paired().await;
    let target = offers::direct(&state, LEAD).await;
    let device = phone.field("deviceId");
    for (id, phone_first, desktop_id) in [
        (
            "from-phone",
            true,
            format!("phone:{}:{device}:from-phone", device.len()),
        ),
        (
            "from-desktop",
            false,
            format!("phone:{}:{device}:from-desktop", device.len()),
        ),
        ("mobile", true, "mobile".to_owned()),
        ("desktop", false, "desktop".to_owned()),
    ] {
        let desktop =
            |label: &str| offers::send(&state, &desktop_id, offers::offer(&target, label), None);
        let mobile = |label: &str| {
            call(
                &phone,
                submit(
                    &conversation,
                    id,
                    Action::SendFirst {
                        label: label.into(),
                    },
                ),
            )
        };
        let other = format!("{id} second");
        let (on_phone, on_desktop) = if phone_first {
            let receipt = mobile(id).await;
            assert!(desktop(id).await.unwrap()["refused"].is_object());
            (receipt, desktop(&other).await.unwrap())
        } else {
            let receipt = desktop(id).await.unwrap();
            assert!(matches!(
                mobile(id).await,
                Reply::Refused {
                    reason: Refusal::LabelUnavailable
                }
            ));
            (mobile(&other).await, receipt)
        };
        let Reply::Accepted { seq, .. } = on_phone else {
            panic!("missing phone receipt")
        };
        let desktop_seq = on_desktop["accepted"]["seq"].as_u64().unwrap();
        assert_ne!(seq, desktop_seq);
        assert!(mobile(if phone_first { id } else { &other }).await == on_phone);
        assert!(
            desktop(if phone_first { &other } else { id })
                .await
                .unwrap()
                == on_desktop
        );
    }
    assert_eq!(state.phone_hub.secrets.slot_count(), 8);
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn an_answer_sees_its_own_receipt_when_a_repeat_finishes_first() {
    let (_root, state, phone, conversation) = paired().await;
    let seq = asked(&state).await["seq"].as_u64().unwrap();
    let gate = Arc::new(Barrier::new(2));
    let holder = &state.phone_hub.secrets;
    holder.test().pause_give = Some(gate.clone());
    let answer = submit(&conversation, "answer", Action::Answer { seq });
    let original = answer.clone();
    let from = phone.clone();
    let attempt = tokio::spawn(async move { call(&from, original).await });
    tokio::time::timeout(HANG_DEADLINE, gate.wait())
        .await
        .unwrap();
    let accepted = call(&phone, answer).await;
    assert!(matches!(accepted, Reply::Accepted{seq:given,..} if given==seq));
    gate.wait().await;
    assert!(attempt.await.unwrap() == accepted);
    assert_eq!(holder.slot_count(), 1);
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn both_clients_reopen_and_retry_offers_that_also_answered_in_words() {
    use super::super::kept_notice_tests::asking;

    let (root, state, phone, conversation) = paired().await;
    let target = offers::direct(&state, LEAD).await;
    let ask = asking(LEAD, "Which way?");
    let post = json!({
        "schemaVersion":1, "agent":ask["sender"],
        "command":{"do":"post","conversation":conversation,"clientId":"open",
            "body":ask["text"],"ask":ask["ask"]},
    });
    let question = personal(&state, "team.personal_command", post)
        .await
        .unwrap();
    let question = question["reply"]["seq"].as_u64().unwrap();
    let request = offers::offer(&target, "Desktop");
    let desktop = offers::send(&state, "first", request.clone(), None)
        .await
        .unwrap();
    let one = desktop["accepted"]["seq"].as_u64().unwrap();
    let send_first = first(&conversation, "Mobile");
    let mobile = call(&phone, send_first.clone()).await;
    let Reply::Accepted { seq: two, .. } = mobile else {
        panic!("phone offer refused")
    };

    // Close the exclusive store to model older rows, keeping the same backend and holder.
    state.phone_hub.shutdown().await;
    let home = crate::team::TeamHome::personal_in(root.path());
    let orgs = home.kept().unwrap();
    let file = home.directory_of(&orgs[0]).unwrap().join("team.sqlite3");
    let pool =
        sqlx::SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(file))
            .await
            .unwrap();
    let changed = sqlx::query(
        "UPDATE message SET answers = ? WHERE conversation = ?
         AND seq IN (?, ?) AND secret_offer IS NOT NULL",
    )
    .bind(json!({"seq":question}).to_string())
    .bind(&conversation)
    .bind(i64::try_from(one).unwrap())
    .bind(i64::try_from(two).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 2);
    pool.close().await;
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    crate::phone_hub::test_support::wait_registered(&state.phone_hub).await;

    for (seq, label) in [(one, "Desktop"), (two, "Mobile")] {
        let status = offers::send(
            &state,
            "read",
            json!({"schemaVersion":1,"offer":{"conversation":conversation,"seq":seq}}),
            None,
        )
        .await
        .unwrap();
        assert_eq!(status["offer"]["label"], label);
        assert!(matches!(
            call(&phone, inspect(&conversation, Some(seq))).await,
            Reply::Preview { card: Preview::Held { label: shown, .. }, .. } if shown == label
        ));
    }
    assert!(offers::send(&state, "first", request, None).await.unwrap() == desktop);
    assert!(call(&phone, send_first).await == mobile);
    assert_eq!(state.phone_hub.secrets.slot_count(), 2);
    state.phone_hub.shutdown().await;
}

fn timed(mut header: Header, deadline_ms: i64) -> Header {
    match &mut header {
        Header::Give(give) => give.lifetime = Lifetime::Until { deadline_ms },
        Header::Inspect { until, .. } => *until = true,
        _ => unreachable!(),
    }
    header
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_deadlines_use_the_same_holder_as_desktop_and_bind_the_retry() {
    let (_root, state, phone, conversation) = paired().await;
    assert!(phone.catalog().await.personal.unwrap().secret_until_v1);
    let seq = asked(&state).await["seq"].as_u64().unwrap();
    let deadline = NOW_MS + 7200000;
    let answer = submit(&conversation, "answer", Action::Answer { seq });
    let preview = timed(inspect(&conversation, Some(seq)), 0);
    assert!(matches!(
        call(&phone, preview.clone()).await,
        Reply::Preview {
            until: true,
            now_ms: NOW_MS,
            card: Preview::Asked { .. },
            ..
        }
    ));
    for at in [NOW_MS, NOW_MS + 7 * 24 * 3600000 + 1] {
        assert!(matches!(
            call(&phone, timed(answer.clone(), at)).await,
            Reply::Refused {
                reason: Refusal::UnsupportedLifetime
            }
        ));
    }
    let give = timed(answer.clone(), deadline);
    let receipt = call(&phone, give.clone()).await;
    assert!(matches!(receipt,Reply::Accepted{seq:s,..} if s==seq));
    assert!(call(&phone, give).await == receipt);
    for changed in [timed(answer.clone(), deadline + 1), answer] {
        assert!(matches!(
            call(&phone, changed).await,
            Reply::Refused {
                reason: Refusal::SettledCard
            }
        ));
    }
    later(&state, 3600001);
    assert!(
        matches!(call(&phone,preview).await,Reply::Preview{card:Preview::Held{deadline_ms:Some(end),repeated:false,..},..} if end==deadline)
    );
    assert!(secret(&state, Some(300), lead_run()).await.unwrap()["value"] == MARKER);
    let offer = first(&conversation, "npm token");
    let sent = timed(offer.clone(), deadline);
    let receipt = call(&phone, sent.clone()).await;
    let Reply::Accepted { seq, .. } = receipt else {
        panic!("offer refused")
    };
    assert!(call(&phone, sent).await == receipt);
    assert!(matches!(
        call(&phone, offer).await,
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    let old = inspect(&conversation, Some(seq));
    assert!(matches!(
        call(&phone, old.clone()).await,
        Reply::Preview {
            until: false,
            card: Preview::Held {
                deadline_ms: None,
                repeated: false,
                ..
            },
            ..
        }
    ));
    let preview = timed(old, 0);
    assert!(
        matches!(call(&phone,preview.clone()).await,Reply::Preview{card:Preview::Held{deadline_ms:Some(end),repeated:true,..},..} if end==deadline)
    );
    for command in ["npm whoami", "npm publish"] {
        assert!(timed_offers::release(&state, command).await);
    }
    later(&state, 7200000);
    assert!(matches!(
        call(&phone, preview).await,
        Reply::Preview {
            card: Preview::Expired {},
            ..
        }
    ));
    let next = timed_offers::attempt(&state, "npm publish").await.unwrap();
    assert!(next.get("value").is_none());
    assert!(next["asked"]["seq"].is_u64());
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_deadline_can_pass_between_reservation_and_installation() {
    let (_root, state, phone, conversation) = paired().await;
    let gate = Arc::new(Barrier::new(2));
    state.phone_hub.secrets.test().pause_install = Some(gate.clone());
    let request = timed(first(&conversation, "npm token"), NOW_MS + 2000);
    let attempt = tokio::spawn(async move { call(&phone, request).await });
    tokio::time::timeout(HANG_DEADLINE, gate.wait())
        .await
        .unwrap();
    later(&state, 2000);
    gate.wait().await;
    assert!(matches!(
        attempt.await.unwrap(),
        Reply::Refused {
            reason: Refusal::SettledCard
        }
    ));
    let next = timed_offers::attempt(&state, "npm publish").await.unwrap();
    assert!(next.get("value").is_none());
    assert!(next["asked"]["seq"].is_u64());
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_can_still_read_an_end_shown_on_an_unattended_desktop() {
    let (_root, state, phone, conversation) = paired().await;
    let now = until::system_now();
    state.phone_hub.secrets.test().now_ms = Some(now);
    let deadline = now + 3600000;
    let asked = asked(&state).await["seq"].as_u64().unwrap();
    let answer = submit(&conversation, "reply", Action::Answer { seq: asked });
    assert!(matches!(
        call(&phone, timed(answer, deadline)).await,
        Reply::Accepted { .. }
    ));
    let Reply::Accepted { seq: sent, .. } =
        call(&phone, timed(first(&conversation, "Release"), deadline)).await
    else {
        panic!("offer refused")
    };
    let state = until::restart(state).await;
    // The restarted holder has no synthetic process table yet.
    computer(&state);
    state.phone_hub.secrets.test().now_ms = Some(until::system_now());
    let desktop = until::notices(&state).await;
    assert_eq!(desktop.as_array().unwrap().len(), 2);
    turn_on(&state.phone_hub, &relay()).await;
    let phone = allow(&state).await;
    for seq in [asked, sent] {
        let Reply::Notice { notice: Some(n) } = call(&phone, Header::Notice {}).await else {
            panic!("notice missing")
        };
        assert_eq!((&n.conversation, n.seq), (&conversation, seq));
        assert!(n.agent.is_some());
        assert!(matches!(
            call(&phone, timed(inspect(&conversation, Some(seq)), 0)).await,
            Reply::Preview {
                card: Preview::Stopped { .. },
                ..
            }
        ));
        assert!(matches!(
            call(
                &phone,
                Header::Told {
                    conversation: conversation.clone(),
                    seq
                }
            )
            .await,
            Reply::Told {}
        ));
    }
    assert_eq!(until::notices(&state).await, json!([]));
    assert!(matches!(
        call(&phone, Header::Notice {}).await,
        Reply::Notice { notice: None }
    ));
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn an_oversized_name_leaves_the_following_notice_readable() {
    let (_root, state, phone, conversation) = paired().await;
    let now = until::system_now();
    state.phone_hub.secrets.test().now_ms = Some(now);
    let mut cards = Vec::new();
    for name in ["First", "Second"] {
        let request = submit(
            &conversation,
            name,
            Action::SendFirst { label: name.into() },
        );
        let Reply::Accepted { seq, .. } = call(&phone, timed(request, now + 3600000)).await else {
            panic!("offer refused")
        };
        cards.push(seq);
    }
    let db = until::closed_workspace_db(&state).await;
    sqlx::query("INSERT OR REPLACE INTO home_agent_name (agent, name) VALUES (?1, ?2)")
        .bind(LEAD)
        .bind("A".repeat(257))
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    let state = until::restart(state).await;
    // The start made the holder anew. The cards ended at the real time.
    computer(&state);
    state.phone_hub.secrets.test().now_ms = Some(until::system_now());
    turn_on(&state.phone_hub, &relay()).await;
    let phone = allow(&state).await;
    for seq in cards {
        let Reply::Notice { notice: Some(n) } = call(&phone, Header::Notice {}).await else {
            panic!("missing notice")
        };
        assert_eq!(n.seq, seq);
        assert!(n.agent.is_none());
        assert!(matches!(
            call(
                &phone,
                Header::Told {
                    conversation: conversation.clone(),
                    seq
                }
            )
            .await,
            Reply::Told {}
        ));
    }
    state.phone_hub.shutdown().await;
}
