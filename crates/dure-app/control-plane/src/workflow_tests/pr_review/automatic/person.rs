use super::*;
use crate::workflow_tests::agent_stake_tests::stop_and_keep;
use std::time::Duration;

const LIST: &str = "agent_runtime.pr_review.waiting.v1";
const PERSON: &str = "agent_runtime.pr_review.person_answer.v1";

impl Project {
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
async fn the_person_can_revise_a_final_answer_and_both_messages_keep_their_speaker() {
    let p = asked().await;
    let yes = p.card().await;
    let mut no = yes.clone();
    no["answer"] = json!("not-yet");
    for reason in [Value::Null, json!(" "), json!("x".repeat(8193))] {
        no["reason"] = reason;
        assert_eq!(p.person(&no).await["state"], "refused");
    }
    no["reason"] = json!("  Keep it.  ");
    assert_eq!(p.reader_answer(&no).await["state"], "not-yet");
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
    assert_eq!(
        p.told(&format!("Not yet from Finch on {pr}: \"  Keep it.  \"")),
        1
    );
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
    let mut p = asked().await;
    let card = p.card().await;
    let mut wrong = card.clone();
    wrong["head"] = json!(&card["head"].as_str().unwrap()[..7]);
    assert_eq!(p.person(&wrong).await["state"], "refused");
    let q = p.question().await.unwrap();
    p.push("another");
    let new = p.pull.revision.clone().unwrap();
    crate::pull_requests::tests::review_forge(Arc::get_mut(&mut p.state).unwrap())(
        "OPEN",
        new.clone(),
    );
    assert_eq!(
        p.person(&card).await["message"],
        format!(
            "PR #12 now waits for Finch's yes on {} against main.",
            &new.head_ref_oid[..7]
        )
    );
    assert_eq!(
        p.state.store.review(q.id).await.unwrap().unwrap().revision,
        q.revision
    );
    assert!(p.question().await.is_none());
    assert_eq!(p.waiting().await, json!([]));
    p.see().await;
    assert_eq!(p.waiting().await, json!([]));
}

#[tokio::test]
async fn a_clean_merge_keeps_the_persons_yes() {
    let mut p = asked().await;
    assert_eq!(p.person(&p.card().await).await["state"], "yes");
    let rev = p.pull.revision.as_mut().unwrap();
    rev.base_ref_oid = commit(p.repo.path(), "base", "base");
    git(&p.checkout, &["merge", "--no-edit", "main"]);
    rev.head_ref_oid = git(&p.checkout, &["rev-parse", "HEAD"]);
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
