use dure_provider_profile::folder_trust_grants;

use super::super::tests::Person;
use super::*;

/// A paired phone the person allowed to answer for them.
fn phone(person: &Person) -> AnsweringPhone {
    let phones = DeviceRegistry::new(&person.dure_home.join(HOME_DIRECTORY));
    let device_id = phones.register("Phone".into()).unwrap().device_id;
    phones.record_connection(&device_id).unwrap();
    assert!(phones.decide_answers(&device_id, true).unwrap());
    AnsweringPhone {
        device_id,
        label: "Phone".into(),
    }
}

/// A start that waits for `folder`, as the backend lists it.
fn start(operation: &str, folder: &str, provider: &str, account: Option<&str>) -> Value {
    json!({
        "operationId": operation, "folder": folder, "providerId": provider,
        "account": account, "accountGone": false, "agentName": "outside",
        "parent": null, "askedAtMs": 1,
    })
}

fn holding(starts: &[Value]) -> Value {
    json!({ "schemaVersion": 1, "questions": starts })
}

fn answer(person: &Person, trust: bool) -> FolderAnswer {
    FolderAnswer {
        operation_id: "start-1".into(),
        folder: person.folder.to_str().unwrap().into(),
        provider_id: "claude".into(),
        account: None,
        server: None,
        trust,
    }
}

/// Trust goes to the start the phone showed and to no other. The starts of that
/// provider and account go on with it where it trusts their folder too; the
/// others are still asked about.
#[test]
fn a_phone_trusts_only_the_start_that_waits_now() {
    let person = Person::new();
    let phone = phone(&person);
    let homes = (person.dure_home.as_path(), person.home.as_path());
    let before = person.records();
    let folder = person.folder.to_str().unwrap();
    let inside = person.folder.join("inside");
    std::fs::create_dir(&inside).unwrap();
    let held = holding(&[
        start("start-0", "/elsewhere", "claude", None),
        start("start-4", inside.to_str().unwrap(), "claude", None),
        start("start-1", folder, "claude", None),
        start("start-2", folder, "claude", Some("claude-work")),
        start("start-3", folder, "antigravity", None),
    ]);
    let always = PhonePermission::always();
    let trust = answer(&person, true);

    for other in [
        FolderAnswer {
            operation_id: "start-9".into(),
            ..trust.clone()
        },
        FolderAnswer {
            operation_id: "start-0".into(),
            ..trust.clone()
        },
        FolderAnswer {
            folder: format!("{folder}/"),
            ..trust.clone()
        },
        FolderAnswer {
            provider_id: "antigravity".into(),
            ..trust.clone()
        },
        FolderAnswer {
            account: Some("claude-work".into()),
            ..trust.clone()
        },
    ] {
        assert_eq!(
            answered(homes, &held, &other, &phone, &always),
            Ok(Answered::Stale),
            "{other:?}"
        );
    }
    for nothing in [holding(&[]), Value::Null] {
        assert_eq!(
            answered(homes, &nothing, &trust, &phone, &always),
            Ok(Answered::Stale)
        );
    }
    assert_eq!(person.records(), before);

    let given = answered(homes, &held, &trust, &phone, &always);
    assert_eq!(
        given,
        Ok(Answered::Trusted(vec!["start-1".into(), "start-4".into()]))
    );
    assert_ne!(person.records(), before);
    let grants = folder_trust_grants(homes.0, homes.1).unwrap();
    assert_eq!(grants.len(), 1);
    assert_eq!(
        grants[0].phone,
        Some(AnsweredPhone {
            name: "Phone".into(),
            device_id: phone.device_id
        })
    );
}

/// A start whose account is gone can be ended from the phone, not trusted.
#[test]
fn a_start_whose_account_is_gone_can_only_be_ended() {
    let person = Person::new();
    let phone = phone(&person);
    let homes = (person.dure_home.as_path(), person.home.as_path());
    let before = person.records();
    let mut gone = start("start-1", person.folder.to_str().unwrap(), "claude", None);
    gone["accountGone"] = json!(true);
    let held = holding(&[gone]);
    let always = PhonePermission::always();
    assert_eq!(
        answered(homes, &held, &answer(&person, true), &phone, &always),
        Ok(Answered::Stale)
    );
    assert_eq!(
        answered(homes, &held, &answer(&person, false), &phone, &always),
        Ok(Answered::End("start-1".into()))
    );
    assert_eq!(person.records(), before);
}

/// A phone that was removed while its answer was on the way changes nothing.
#[test]
fn a_removed_phone_neither_trusts_nor_ends() {
    let person = Person::new();
    let phone = phone(&person);
    let homes = (person.dure_home.as_path(), person.home.as_path());
    let before = person.records();
    let held = holding(&[start(
        "start-1",
        person.folder.to_str().unwrap(),
        "claude",
        None,
    )]);
    let removed = PhonePermission::told_by(|| false);
    for trust in [true, false] {
        assert_eq!(
            answered(homes, &held, &answer(&person, trust), &phone, &removed),
            Err(ENDED.into()),
            "trust: {trust}"
        );
    }
    assert_eq!(person.records(), before);
    assert!(folder_trust_grants(homes.0, homes.1).unwrap().is_empty());
}

/// The person said no to the phone, or hasn't said yes yet.
#[test]
fn a_phone_the_person_has_not_allowed_neither_trusts_nor_ends() {
    let person = Person::new();
    let phone = phone(&person);
    let homes = (person.dure_home.as_path(), person.home.as_path());
    let before = person.records();
    let folder = person.folder.to_str().unwrap();
    let held = holding(&[start("start-1", folder, "claude", None)]);
    let always = PhonePermission::always();
    let phones = DeviceRegistry::new(&person.dure_home.join(HOME_DIRECTORY));
    assert!(phones.decide_answers(&phone.device_id, false).unwrap());
    for trust in [true, false] {
        assert_eq!(
            answered(homes, &held, &answer(&person, trust), &phone, &always),
            Err(NOT_ALLOWED.into()),
            "trust: {trust}"
        );
    }
    assert_eq!(person.records(), before);
    assert!(folder_trust_grants(homes.0, homes.1).unwrap().is_empty());
}

/// The main window adds only names: a question it hasn't named is shown by
/// what the backend holds.
#[test]
fn a_phone_is_shown_what_the_backend_holds() {
    let mut unlisted = start("start-3", "/work/three", "claude", None);
    unlisted["parent"] = json!({ "agentId": "agent-7" });
    unlisted["schedule"] = json!({ "scheduleId": "nightly", "name": "Nightly review" });
    let held = holding(&[
        start("start-1", "/work/one", "claude", Some("claude-work")),
        start("start-2", "/work/two", "antigravity", None),
        unlisted,
    ]);
    let names: Vec<QuestionNames> = serde_json::from_value(json!([
        { "operationId": "start-1", "provider": "Claude Code", "account": "Work", "askedBy": "planner" },
        { "operationId": "start-9", "account": "Other" },
    ]))
    .unwrap();
    let shown = described(HERE, &held, &by_start(names));
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0].folder, "/work/one");
    assert_eq!(shown[0].account_name.as_deref(), Some("Work"));
    assert_eq!(shown[0].asked_by.as_deref(), Some("planner"));
    assert_eq!(shown[1].provider_id, "antigravity");
    assert_eq!((&shown[1].account_name, &shown[1].asked_by), (&None, &None));
    assert_eq!(shown[1].agent_name, "outside");
    assert_eq!(shown[0].provider_name.as_deref(), Some("Claude Code"));
    // The asker is there also where the window doesn't list it.
    assert_eq!(shown[2].asked_by.as_deref(), Some("agent-7"));
    assert_eq!(shown[2].schedule.as_deref(), Some("Nightly review"));
    assert_eq!(shown[1].schedule, None);
}

/// A start that goes on is asked about no more, whatever an older read says.
#[test]
fn an_answered_start_leaves_the_phones_while_it_goes_on() {
    let held = holding(&[
        start("start-1", "/work", "claude", None),
        start("start-2", "/other", "claude", None),
    ]);
    let kept = BTreeMap::from([(HERE.to_owned(), (1, held.clone()))]);
    let asked = |going_on: &[&str]| {
        let going_on = going_on
            .iter()
            .map(|start| (HERE.to_owned(), (*start).to_owned()))
            .collect();
        asked_now(&kept, &BTreeMap::new(), &going_on)
            .into_iter()
            .map(|asked| asked.operation_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(asked(&["start-1"]), ["start-2"]);
    assert_eq!(asked(&[]), ["start-1", "start-2"]);
    assert_eq!(question(&held, "start-1")["agentName"], "outside");
}

/// A server names its starts itself. What the window calls one, and an answer to
/// it, stays with that server's, also where this computer or another server has a
/// start of the same name. A phone is shown none whose server has no name yet.
#[test]
fn a_question_on_a_server_is_its_own() {
    let names: Vec<QuestionNames> = serde_json::from_value(json!([
        { "operationId": "start-1", "account": "Mine" },
        { "operationId": "start-1", "askedBy": "planner", "server": { "id": "ssh-box", "name": "build-box" } },
    ]))
    .unwrap();
    let named = by_start(names);
    let held = |folder: &str| holding(&[start("start-1", folder, "claude", None)]);
    let mut kept = BTreeMap::new();
    keep(&mut kept, "a-box", 3, &held("/srv/unnamed"));
    keep(&mut kept, "ssh-box", 2, &held("/srv/cedar"));
    keep(&mut kept, HERE, 1, &held("/work"));
    let shown = |going_on: &[&str]| {
        let going_on = going_on
            .iter()
            .map(|place| ((*place).to_owned(), "start-1".to_owned()));
        asked_now(&kept, &named, &going_on.collect())
            .into_iter()
            .map(|asked| {
                (
                    asked.folder,
                    asked.server.map(|server| server.name),
                    asked.asked_by,
                )
            })
            .collect::<Vec<_>>()
    };
    let here = ("/work".to_owned(), None, None);
    let there = (
        "/srv/cedar".to_owned(),
        Some("build-box".to_owned()),
        Some("planner".to_owned()),
    );
    assert_eq!(shown(&[]), [here.clone(), there.clone()]);
    assert_eq!(shown(&[HERE]), [there]);
    assert_eq!(shown(&["ssh-box"]), [here]);
}

#[test]
fn an_older_reading_never_lands_after_a_newer_one() {
    let mut kept = BTreeMap::new();
    let newer = holding(&[]);
    keep(&mut kept, "ssh-box", 2, &newer);
    keep(
        &mut kept,
        "ssh-box",
        1,
        &holding(&[start("start-1", "/srv", "claude", None)]),
    );
    assert_eq!(kept["ssh-box"], (2, newer));
}

/// The server is the phone's word, so an answer counts only where the main window
/// named that start on it. This app has no backend: whatever would ask one says that
/// nothing was confirmed.
#[test]
fn an_answer_about_a_start_nobody_named_on_that_server_asks_no_backend() {
    let person = Person::new();
    let app = tauri::test::mock_builder()
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let answers = AppFolderAnswers {
        app: app.handle().clone(),
    };
    let names = |operation: &str, server: Value| {
        serde_json::from_value::<QuestionNames>(json!({
            "operationId": operation, "server": server,
        }))
        .unwrap()
    };
    let on = |server: &str| json!({ "id": server, "name": server });
    *lock(&NAMED) = by_start(vec![
        names("own", Value::Null),
        names("start-1", on("named-box")),
        names("start-2", on("other-box")),
    ]);
    for (server, operation, outcome) in [
        ("named-box", "start-1", FolderAnswerOutcome::Unconfirmed),
        (HERE, "own", FolderAnswerOutcome::Stale),
        (HERE, "start-1", FolderAnswerOutcome::Stale),
        ("connected-box", "start-1", FolderAnswerOutcome::Stale),
        ("named-box", "start-2", FolderAnswerOutcome::Stale),
    ] {
        for trust in [true, false] {
            let answer = FolderAnswer {
                operation_id: operation.into(),
                server: Some(server.into()),
                ..answer(&person, trust)
            };
            let told = answers.answer(&answer, &phone(&person), &PhonePermission::always());
            assert_eq!(told.outcome, outcome, "{server} {operation} {trust}");
        }
    }
    lock(&NAMED).clear();
}

/// After a Trust on a server, the phones stop asking only about the starts in that
/// folder. The backend there reads the provider's record for the others.
#[test]
fn after_a_trust_there_the_starts_of_that_provider_and_account_may_go_on() {
    let mut gone = start("start-4", "/srv/cedar", "claude", None);
    gone["accountGone"] = json!(true);
    let held = holding(&[
        start("start-0", "/srv/elsewhere", "claude", None),
        start("start-1", "/srv/cedar", "claude", None),
        start("start-2", "/srv/cedar", "claude", Some("claude-work")),
        start("start-3", "/srv/cedar", "codex", None),
        gone,
        start("start-5", "/srv/cedar", "claude", None),
    ]);
    let waiting = waiting(&held);
    assert_eq!(
        go_on_there(&waiting, &waiting[1]),
        GoOn {
            trusted: vec!["start-1".into(), "start-5".into()],
            perhaps: vec!["start-0".into()],
        }
    );
}

/// The phone says that nothing was trusted, or that a start didn't end, only where
/// that is so.
#[test]
fn what_a_server_did_not_confirm_is_not_called_refused() {
    for (code, means) in [
        ("folder_trust_other_app", NotGiven::Refused),
        ("folder_trust_home_folder", NotGiven::Refused),
        ("backend_transport_capability_missing", NotGiven::Refused),
        (NOT_ALLOWED, NotGiven::Refused),
        ("folder_trust_not_asked", NotGiven::Over),
        ("agent_spawn_operation_not_found", NotGiven::Over),
        ("folder_trust_folder_changed", NotGiven::Changed),
        ("folder_trust_answer_used", NotGiven::Lost),
        ("backend_transport_eof", NotGiven::Lost),
        ("backend_transport_not_wanted", NotGiven::Lost),
        ("backend_request_worker_failed", NotGiven::Lost),
    ] {
        assert_eq!(not_given(code), means, "{code}");
    }
    let refused = |code: &str| Err::<Value, _>(code.to_owned());
    let after = |code| after_ending(refused(code));
    assert_eq!(
        after_ending(Ok(json!({ "ended": true }))),
        Ok(FolderAnswerOutcome::Ended)
    );
    // The first try ended it, and its reply got lost.
    assert_eq!(
        after("agent_spawn_operation_not_found"),
        Ok(FolderAnswerOutcome::Stale)
    );
    assert_eq!(
        after("backend_transport_eof"),
        Ok(FolderAnswerOutcome::Unconfirmed)
    );
    assert_eq!(after("other"), Err("other".to_owned()));
    assert_eq!(
        in_time(Err(BackendFailure::deadline_exceeded())),
        Ok(FolderAnswerOutcome::Unconfirmed)
    );
    assert_eq!(in_time(Err(failure("other".into()))), Err("other".into()));
}

/// "Trusted" only where the start went on: it can also fail before anything looks
/// at the trust.
#[test]
fn a_trust_the_server_did_not_confirm_is_told_by_what_the_start_came_to() {
    use FolderAnswerOutcome::{Stale, Trusted, Unconfirmed};
    let waits = json!({
        "state": "retry_required",
        "recovery": { "error_code": "agent_spawn_waiting_for_folder_trust" },
    });
    let failed = json!({
        "state": "retry_required",
        "recovery": { "error_code": "agent_spawn_prepare_failed" },
    });
    for (receipt, lost, changed) in [
        (json!({ "state": "succeeded" }), Trusted, Trusted),
        (json!({ "status": "active" }), Trusted, Trusted),
        (json!({ "status": "starting" }), Unconfirmed, Stale),
        (waits, Unconfirmed, Stale),
        (failed, Unconfirmed, Stale),
    ] {
        let settled = Ok(json!({ "receipt": receipt }));
        assert_eq!(after_going_on(&NotGiven::Lost, &settled), lost, "{receipt}");
        assert_eq!(
            after_going_on(&NotGiven::Changed, &settled),
            changed,
            "{receipt}"
        );
        assert_eq!(no_longer_waits(&settled), lost == Trusted, "{receipt}");
    }
    for (code, told) in [
        ("agent_spawn_operation_not_found", Stale),
        ("backend_transport_eof", Unconfirmed),
    ] {
        let settled = Err(code.to_owned());
        assert_eq!(after_going_on(&NotGiven::Lost, &settled), told, "{code}");
        assert_eq!(no_longer_waits(&settled), told == Stale, "{code}");
    }
}

/// The window says the names whenever any list changes, also while a server hangs.
#[tokio::test]
async fn one_place_is_read_once_at_a_time_however_often_it_is_named() {
    static PLACES: Mutex<BTreeMap<String, Arc<Soon>>> = Mutex::new(BTreeMap::new());
    let reads = Arc::new(AtomicU64::new(0));
    let (answer, hangs) = (Arc::new(tokio::sync::Notify::new()), Arc::clone(&reads));
    let publish = {
        let answer = Arc::clone(&answer);
        move || {
            let (reads, answer) = (Arc::clone(&hangs), Arc::clone(&answer));
            async move {
                reads.fetch_add(1, Ordering::Relaxed);
                answer.notified().await;
                true
            }
        }
    };
    let first = read_soon(&PLACES, "box".into(), publish.clone()).unwrap();
    for _ in 0..5 {
        assert!(read_soon(&PLACES, "box".into(), publish.clone()).is_none());
    }
    let mut first = Box::pin(first);
    // It hangs in its first reading.
    let hung = tokio::time::timeout(Duration::from_millis(20), &mut first).await;
    assert!(hung.is_err());
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    // Named again meanwhile: one more reading, not one each.
    for _ in 0..5 {
        assert!(read_soon(&PLACES, "box".into(), publish.clone()).is_none());
    }
    answer.notify_one();
    let again = tokio::time::timeout(Duration::from_millis(20), &mut first).await;
    assert!(again.is_err());
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    answer.notify_one();
    first.await;
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    assert!(lock(&PLACES).is_empty());
}

/// A server can list any number of starts, some of them twice.
#[test]
fn one_servers_many_questions_hide_none_of_another() {
    let mut kept = BTreeMap::new();
    let mut names = Vec::new();
    let named = |operation: &str, server: &str| {
        serde_json::from_value::<QuestionNames>(json!({
            "operationId": operation, "server": { "id": server, "name": server },
        }))
        .unwrap()
    };
    let mut many = vec![start("many-0", "/srv", "claude", None)];
    for n in 0..MAX_FOLDER_QUESTIONS + 4 {
        many.push(start(&format!("many-{n}"), "/srv", "claude", None));
        names.push(named(&format!("many-{n}"), "a-box"));
    }
    names.push(named("one", "z-box"));
    keep(&mut kept, "a-box", 1, &holding(&many));
    keep(
        &mut kept,
        "z-box",
        2,
        &holding(&[start("one", "/srv", "claude", None)]),
    );
    keep(
        &mut kept,
        HERE,
        3,
        &holding(&[start("own", "/work", "claude", None)]),
    );
    let asked = asked_now(&kept, &by_start(names), &BTreeSet::new());
    let asked: Vec<_> = asked.into_iter().map(|asked| asked.operation_id).collect();
    assert_eq!(asked[..4], ["own", "many-0", "one", "many-1"]);
    assert_eq!(asked.len(), MAX_FOLDER_QUESTIONS + 2);
    forget(&mut kept, "z-box", "one");
    assert_eq!(kept["z-box"].1, holding(&[]));
}
