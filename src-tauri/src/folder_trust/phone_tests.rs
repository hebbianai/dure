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
    assert_eq!(agent_name(&held, "start-1"), "outside");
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

/// The server's backend reads the provider's record for each of these again.
#[test]
fn after_a_trust_the_starts_of_that_provider_and_account_may_go_on() {
    let mut gone = start("start-4", "/srv", "claude", None);
    gone["accountGone"] = json!(true);
    let held = holding(&[
        start("start-0", "/srv/elsewhere", "claude", None),
        start("start-1", "/srv/cedar", "claude", None),
        start("start-2", "/srv/cedar", "claude", Some("claude-work")),
        start("start-3", "/srv/cedar", "codex", None),
        gone,
    ]);
    let waiting = waiting(&held);
    assert_eq!(may_go_on(&waiting, &waiting[1]), ["start-1", "start-0"]);
}
