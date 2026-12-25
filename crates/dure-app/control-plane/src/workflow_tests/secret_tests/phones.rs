//! A paired connection to a real hub, with synthetic agents and process roots.
use super::*;
use crate::phone_hub::test_support::{Phone, phone_registry, relay, turn_on};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::secret::{
    Action, Header, Lifetime, Outgoing, Preview, Refusal, Reply, Source, Submission, read_reply,
};
use std::time::Duration;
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
    let phone = Phone::pair(&state.phone_hub).await;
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
    let phone = phone.clone();
    tokio::task::spawn_blocking(move || {
        let mut stream = phone.connect(HubRequest::SecretV1);
        assert!(matches!(read_reply(&mut stream), Ok(Reply::Ready {})));
        Outgoing::new(&header, bytes)
            .unwrap()
            .send(&mut stream)
            .unwrap();
        read_reply(&mut stream).unwrap()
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
async fn a_phone_previews_and_answers_only_its_holders_direct_card() {
    let (_root, state, phone, conversation) = paired().await;
    assert!(phone.catalog().await.personal.unwrap().secret_v1);
    let card = asked(&state).await;
    let seq = card["seq"].as_u64().unwrap();
    let wrong = Header::Inspect {
        conversation: conversation.clone(),
        agent_id: OTHER.into(),
        seq: Some(seq),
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
        matches!(read,Reply::Preview{card:Preview::Held{label,source:Source::Phone{name}},..} if label=="Publishing" && name=="phone")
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
    let seq = tokio::time::timeout(Duration::from_secs(20), async {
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
async fn two_phones_and_removal_before_or_after_card_commit_finish_without_installing_for_the_removed_phone()
 {
    for (before, remove) in [(true, true), (false, true), (false, false)] {
        change_permission(before, remove).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_phone_can_reinspect_a_card_seen_before_installation() {
    let (_root, state, phone, conversation) = paired().await;
    let other = allow(&state).await;
    let gate = Arc::new(Barrier::new(2));
    state.phone_hub.secrets.test().pause_install = Some(gate.clone());
    let request = first(&conversation, "Pending");
    let attempt = tokio::spawn(async move { call(&phone, request).await });
    tokio::time::timeout(Duration::from_secs(8), gate.wait())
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
async fn a_session_that_stops_during_preparation_cannot_accept_a_give() {
    let (_root, state, phone, conversation) = paired().await;
    let gate = Arc::new(Barrier::new(2));
    let holder = &state.phone_hub.secrets;
    holder.test().pause_install = Some(gate.clone());
    let request = first(&conversation, "Pending");
    let attempt = tokio::spawn(async move { call(&phone, request).await });
    tokio::time::timeout(Duration::from_secs(8), gate.wait())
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
