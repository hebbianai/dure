use super::*;
use crate::workflow_tests::agent_stake_tests::stop_and_keep;
use std::time::Duration;

const LIST: &str = "agent_runtime.pr_review.waiting.v1";
const PERSON: &str = "agent_runtime.pr_review.person_answer.v1";

impl Project {
    fn merge_main(&mut self) {
        let rev = self.pull.revision.as_mut().unwrap();
        rev.base_ref_oid = commit(self.repo.path(), "base", "base");
        git(&self.checkout, &["merge", "--no-edit", "main"]);
        rev.head_ref_oid = git(&self.checkout, &["rev-parse", "HEAD"]);
    }

    fn show_revision(&mut self) {
        crate::pull_requests::tests::review_forge(Arc::get_mut(&mut self.state).unwrap())(
            "OPEN",
            self.pull.revision.clone().unwrap(),
        );
    }

    async fn age(&self, minutes: i64) -> i64 {
        let asked = crate::now_ms().unwrap() - minutes * MINUTE;
        let db = review_db(&self.state).await;
        sqlx::query(
            "UPDATE pull_request_questions SET review_json=json_set(review_json,'$.asked',?)",
        )
        .bind(asked)
        .execute(&db)
        .await
        .unwrap();
        db.close().await;
        asked
    }

    async fn waiting(&self) -> Value {
        let response = request_over_test_connection(
            self.state.clone(),
            LIST,
            LIST,
            json!({"schemaVersion":1}),
        )
        .await;
        assert!(response["result"]["questions"].is_array(), "{response}");
        response["result"]["questions"].clone()
    }

    async fn card(&self) -> Value {
        self.age(61).await;
        let q = self.question().await.unwrap();
        self.state
            .storage_inspection
            .set_test_allow_desktop_caller(true);
        self.state
            .storage_inspection
            .set_test_signed_desktop_caller(true);
        self.state.phone_hub.secrets.test().parents = Some([(21, 20)].into());
        json!({"schemaVersion":1,"id":q.id.to_string(),"head":q.head,"answer":"yes"})
    }

    async fn person(&self, body: &Value) -> Value {
        let response =
            request_over_test_connection(self.state.clone(), PERSON, PERSON, body.clone()).await;
        assert!(response["result"]["state"].is_string(), "{response}");
        response["result"].clone()
    }

    async fn reader_answer(&self, card: &Value) -> Value {
        let mut body = card.clone();
        body.as_object_mut().unwrap().remove("head");
        let wire = test_request(&self.state, ANSWER, &["agent_runtime.pr_review.v1"], body);
        let peer = Peer(ProcessDescriptor {
            process_id: 21,
            start_marker: "start".into(),
        });
        crate::pull_requests::review::dispatch(
            &self.state,
            &serde_json::from_value(wire).unwrap(),
            Some(&peer),
        )
        .await
        .unwrap()
    }
}

async fn asked() -> Project {
    let mut p = Project::enabled().await;
    p.see().await;
    p
}

#[tokio::test]
async fn waiting_is_local_to_the_saved_comparison_even_after_the_reader_ends() {
    let mut p = Project::new(Some("* @all\n/db/ @finch\ndb/private/\n"), "").await;
    p.enable().await;
    p.push("elsewhere");
    p.push("db/private/other");
    p.push("db/with spaces.sql");
    p.see().await;
    p.age(59).await;
    assert_eq!(p.waiting().await, json!([]));
    let asked = p.age(61).await;
    let q = p.question().await.unwrap();
    let expected = json!([{"id":q.id.to_string(),"authorId":p.author,"readerId":p.reader,
        "number":12,"url":p.pull.url,"head":q.head,"reader":"Finch","askedMs":asked,
        "files":["db/new.sql","db/with spaces.sql"]}]);
    assert_eq!(p.waiting().await, expected);
    stop_and_keep(&p.state, &p.reader).await;
    p.deliver().await;
    assert_eq!(p.waiting().await, expected);
    assert_eq!(p.state.pull_requests.comparisons.load(Ordering::Relaxed), 1);
    p.push("more");
    p.see().await;
    assert_eq!(p.waiting().await, json!([]));
}

#[tokio::test]
async fn unreadable_files_are_absent_and_the_person_releases_the_next_question() {
    let mut p = Project::enabled().await;
    p.pull.revision = Some(live('a'));
    two(&mut p).await;
    let card = p.card().await;
    let list = p.waiting().await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(list[0].get("files").is_none());
    assert_eq!(p.person(&card).await["state"], "yes");
    p.deliver().await;
    assert_eq!(p.told("review PR #12"), 0);
    assert_eq!(p.told("review PR #13"), 1);
    assert_eq!(p.waiting().await[0]["number"], 13);
}

#[tokio::test]
async fn an_answer_the_person_has_not_seen_stands_and_their_own_can_be_revised() {
    let mut p = asked().await;
    let yes = p.card().await;
    let mut no = yes.clone();
    no["answer"] = json!("not-yet");
    for reason in [Value::Null, json!(" "), json!("x".repeat(8193))] {
        no["reason"] = reason;
        assert_eq!(p.person(&no).await["state"], "refused");
    }
    no["reason"] = json!("  Keep it.  ");
    assert_eq!(p.reader_answer(&no).await["state"], "not-yet");
    assert_eq!(
        p.person(&yes).await["message"],
        "Not yet from Finch:   Keep it.  "
    );
    assert_eq!(p.waiting().await, json!([]));
    let q = p.question().await.unwrap();
    p.deliver().await;
    let pr = format!("PR #12 ({}) at {}", p.pull.url, q.head);
    assert_eq!(
        p.told(&format!("Not yet from Finch on {pr}: \"  Keep it.  \"")),
        1
    );
    assert_eq!(p.told("The person said yes"), 0);
    p.push("next");
    p.see().await;
    p.show_revision();
    let yes = p.card().await;
    no["id"] = yes["id"].clone();
    no["head"] = yes["head"].clone();
    assert_eq!(p.person(&yes).await["state"], "yes");
    let q = p.question().await.unwrap();
    let refusal = format!(
        "The person already answered for PR #12 at {}.",
        &q.head[..7]
    );
    assert_eq!(p.reader_answer(&no).await["message"], refusal);
    assert_eq!(p.waiting().await, json!([]));
    p.deliver().await;
    let pr = format!("PR #12 ({}) at {}", p.pull.url, q.head);
    assert_eq!(p.told(&format!("The person said yes to {pr}.")), 1);
    assert_eq!(p.person(&no).await["state"], "not-yet");
    p.deliver().await;
    assert_eq!(
        p.told(&format!(
            "Not yet from the person on {pr}: \"  Keep it.  \""
        )),
        1
    );
    assert_eq!(p.listed().await[0]["review"]["answeredBy"], "person");
    assert_eq!(p.reader_answer(&yes).await["message"], refusal);
}

#[tokio::test]
async fn asking_again_names_the_person_for_their_answer_and_their_earlier_yes() {
    let mut p = asked().await;
    let yes = p.card().await;
    let mut no = yes.clone();
    no["answer"] = json!("not-yet");
    no["reason"] = json!("Keep it.");
    for (answer, refusal) in [
        (&no, "Not yet from the person: Keep it."),
        (&yes, "The person already said yes to this commit."),
    ] {
        assert_eq!(p.person(answer).await["answeredBy"], "person");
        let again = p.manual().await;
        assert_eq!(again["state"], answer["answer"], "{again}");
        assert_eq!(again["answeredBy"], "person");
        std::mem::swap(&mut p.reader, &mut p.next);
        assert_eq!(p.manual().await["message"], refusal);
        std::mem::swap(&mut p.reader, &mut p.next);
    }
    p.push("more");
    for _ in 0..2 {
        let next = p.manual().await;
        assert_eq!(next["state"], "waiting", "{next}");
        assert_eq!(next["previous"], yes["head"]);
        assert_eq!(next["previousAnsweredBy"], "person");
        assert!(next.get("answeredBy").is_none());
    }
}

#[tokio::test]
async fn simultaneous_answers_count_once_even_if_both_say_yes() {
    let mut p = asked().await;
    let card = p.card().await;
    let pull = p.passed();
    crate::pull_requests::tests::answer_together(Arc::get_mut(&mut p.state).unwrap(), pull);
    let (reader, person) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(p.reader_answer(&card), p.person(&card))
    })
    .await
    .unwrap();
    let (winner, loser) = if reader["state"] == "yes" {
        (reader, person)
    } else {
        (person, reader)
    };
    assert_eq!(winner["state"], "yes", "{winner}");
    assert_eq!(
        loser["message"],
        "The review changed while Dure checked GitHub. Try again."
    );
    p.deliver().await;
    assert_eq!(p.told("said yes"), 1);
}

#[tokio::test]
async fn the_person_answers_only_the_full_head_the_forge_still_reports() {
    let mut p = Project::new(None, "").await;
    p.setting(json!({"readerId":p.reader,"backend":"work"}))
        .await;
    p.see().await;
    let card = p.card().await;
    let mut wrong = card.clone();
    wrong["head"] = json!(&card["head"].as_str().unwrap()[..7]);
    assert_eq!(p.person(&wrong).await["state"], "refused");
    let q = p.question().await.unwrap();
    p.push("another");
    let new = p.pull.revision.clone().unwrap();
    let pull = p.passed();
    crate::pull_requests::tests::answer_together(Arc::get_mut(&mut p.state).unwrap(), pull);
    let wire = test_request(&p.state, PERSON, &[PERSON], card.clone());
    let request = serde_json::from_value(wire).unwrap();
    let second = crate::pull_requests::review::dispatch(&p.state, &request, None);
    let (one, two) = tokio::join!(p.person(&card), second);
    let two = two.unwrap();
    let moved = if one["state"] == "moved" { one } else { two };
    let question = &moved["question"];
    assert_eq!(moved["state"], "moved", "{moved}");
    assert_eq!(moved["base"], "main");
    assert_eq!(question["head"], new.head_ref_oid);
    assert_eq!(question["askedMs"], q.details.asked);
    assert_eq!(question["files"], json!(["another", "db/new.sql"]));
    assert_eq!(
        p.state.store.review(q.id).await.unwrap().unwrap().revision,
        q.revision
    );
    assert_eq!(p.waiting().await, json!([question]));
    p.see().await;
    assert_eq!(p.waiting().await, json!([question]));
    p.deliver().await;
    assert_eq!(p.told("review PR #12"), 1);
    assert_eq!(p.told("yes --backend work"), 1);
    assert_eq!(
        p.question().await.unwrap().details.project,
        q.details.project
    );
    // Pressing the old card again only shows what waits now.
    assert_eq!(p.person(&card).await, moved);
    let next =
        json!({"schemaVersion":1,"id":question["id"],"head":question["head"],"answer":"yes"});
    assert_eq!(p.person(&next).await["state"], "yes");
    assert!(p.question().await.unwrap().by_person);
    assert_eq!(p.waiting().await, json!([]));
}

#[tokio::test]
async fn a_very_large_pull_request_lists_some_files_and_how_many_more() {
    let mut p = Project::enabled().await;
    for n in 0..60 {
        fs::write(p.checkout.join(format!("{n}.sql")), "").unwrap();
    }
    p.push("last.sql");
    p.see().await;
    p.card().await;
    let shown = &p.waiting().await[0];
    let more = shown["moreFiles"].as_u64().unwrap();
    assert_eq!(shown["files"].as_array().unwrap().len(), 50);
    assert_eq!(more, 12);
}

#[tokio::test]
async fn a_push_the_observer_saw_first_keeps_the_card_and_its_time() {
    let mut p = asked().await;
    let (card, old) = (p.card().await, p.question().await.unwrap());
    p.push("more");
    p.see().await;
    p.show_revision();
    let list = p.waiting().await;
    assert_ne!(list[0]["id"], card["id"]);
    assert_eq!(list[0]["askedMs"], old.details.asked);
    assert_eq!(p.person(&card).await["question"], list[0]);
    assert_eq!(p.waiting().await, list);
}

#[tokio::test]
async fn only_the_person_moves_a_waiting_question_to_a_new_base() {
    let mut p = asked().await;
    let card = p.card().await;
    let rev = p.pull.revision.as_mut().unwrap();
    rev.base_ref_name = "release".into();
    p.show_revision();
    let late = p.reader_answer(&card).await;
    assert_eq!(
        late["message"],
        format!(
            "PR #12 now waits for Finch's yes on {} against release.",
            &card["head"].as_str().unwrap()[..7]
        )
    );
    assert_eq!(p.waiting().await[0]["id"], card["id"]);
    let moved = p.person(&card).await;
    assert_eq!(moved["state"], "moved");
    assert_eq!(moved["base"], "release");
    assert_ne!(moved["question"]["id"], card["id"]);
    assert_eq!(p.waiting().await, json!([moved["question"]]));
}

#[tokio::test]
async fn a_new_base_with_no_owned_changes_retires_the_question() {
    let mut p = asked().await;
    let card = p.card().await;
    let rev = p.pull.revision.as_mut().unwrap();
    rev.base_ref_name = "release".into();
    rev.base_ref_oid = rev.head_ref_oid.clone();
    p.show_revision();
    assert_eq!(p.person(&card).await["state"], "refused");
    assert_eq!(p.waiting().await, json!([]));
}

#[tokio::test]
async fn moving_to_a_clean_merge_needs_no_second_yes() {
    let mut p = asked().await;
    assert_eq!(p.person(&p.card().await).await["state"], "yes");
    git(&p.checkout, &["switch", "-c", "temporary"]);
    p.push("temporary");
    p.see().await;
    let card = p.card().await;
    git(&p.checkout, &["switch", "-"]);
    p.merge_main();
    p.show_revision();
    let reply = p.person(&card).await;
    assert_eq!(reply["state"], "refused");
    assert!(
        reply["message"]
            .as_str()
            .unwrap()
            .starts_with("Your yes carried over")
    );
    assert_eq!(p.waiting().await, json!([]));
    assert_eq!(p.listed().await[0]["review"]["state"], "yes");
}

#[tokio::test]
async fn a_clean_merge_keeps_the_persons_yes() {
    let mut p = asked().await;
    assert_eq!(p.person(&p.card().await).await["state"], "yes");
    p.merge_main();
    p.see().await;
    let review = &p.listed().await[0]["review"];
    assert_eq!(review["head"], p.question().await.unwrap().head);
    assert_eq!(review["state"], "yes");
    assert_eq!(review["answeredBy"], "person");
}

#[tokio::test]
async fn only_the_signed_local_app_can_speak_for_the_person() {
    let p = asked().await;
    let body = p.card().await;
    let can_answer = async || {
        request_over_test_connection(p.state.clone(), LIST, LIST, json!({"schemaVersion":1})).await
            ["result"]["canAnswer"]
            .clone()
    };
    assert_eq!(can_answer().await, true);
    // Without a signature even the desktop app outside every agent is refused.
    p.state
        .storage_inspection
        .set_test_signed_desktop_caller(false);
    assert_eq!(can_answer().await, false);
    let request = test_request(&p.state, PERSON, &[PERSON], body.clone());
    let refused = async |request: &Value| {
        let reply: Value =
            serde_json::from_slice(&exchange_over_test_connection(p.state.clone(), request).await)
                .unwrap();
        assert_eq!(
            reply["error"]["code"], "backend_operation_unavailable",
            "{reply}"
        );
    };
    refused(&request).await;
    crate::workflow_tests::storage_tests::desktop_refusals(
        &p.state,
        PERSON,
        PERSON,
        body.clone(),
        || {},
    )
    .await;
    // Nor does the signed app speak for a person on another computer.
    p.state
        .storage_inspection
        .set_test_signed_desktop_caller(true);
    let remote = [PERSON, "backend.transport.ssh_gateway"];
    refused(&test_request(&p.state, PERSON, &remote, body)).await;
    assert_eq!(p.question().await.unwrap().state, "waiting");
}
