use super::*;
use crate::test_hub::TestHub;
use dure_hub_protocol::hello::HubRequest;
use serde_json::Value;

fn vector() -> Value {
    serde_json::from_str(include_str!(
        "../../../dure-hub-protocol/testdata/folder-question-v1.json"
    ))
    .unwrap()
}

fn published() -> Arc<FolderQuestionState> {
    let state = Arc::new(FolderQuestionState::default());
    state.set(serde_json::from_value(vector()["published"].clone()).unwrap());
    state
}

fn answer() -> FolderAnswer {
    serde_json::from_value(vector()["request"].clone()).unwrap()
}

fn phone() -> AnsweringPhone {
    AnsweringPhone {
        device_id: "device-1".into(),
        label: "Phone".into(),
    }
}

/// An app that trusts whatever it is asked to, and records it.
#[derive(Default)]
struct Answered(Mutex<Vec<(FolderAnswer, AnsweringPhone)>>);

impl FolderAnswers for Answered {
    fn answer(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        _: &PhonePermission,
    ) -> HubFolderAnswerResult {
        let mut answered = self.0.lock().unwrap();
        answered.push((answer.clone(), phone.clone()));
        HubFolderAnswerResult::new(FolderAnswerOutcome::Trusted)
    }
}

/// What a phone is served of what the app published is the shared vector's
/// catalog: a folder it can't show as written is the computer's to answer.
#[test]
fn a_phone_is_served_only_what_it_can_show_as_written() {
    let (here, on_servers) = by_place(published().get());
    for (served, field) in [
        (here, "folder_questions"),
        (on_servers, "server_folder_questions"),
    ] {
        assert_eq!(
            serde_json::to_value(served).unwrap(),
            vector()["catalog"][field]
        );
    }

    let base: HubFolderQuestion = serde_json::from_value(vector()["published"][0].clone()).unwrap();
    let state = FolderQuestionState::default();
    for folder in [
        "/Users/dev/two\nlines".to_string(),
        "/Users/dev/tab\there".to_string(),
        "/Users/dev/zero\u{200b}width".to_string(),
        format!("/{}", "a".repeat(MAX_FOLDER_QUESTION_PATH_BYTES)),
    ] {
        state.set(vec![HubFolderQuestion {
            folder: folder.clone(),
            ..base.clone()
        }]);
        assert!(state.get().is_empty(), "{folder:?}");
    }
    let spaced = HubFolderQuestion {
        folder: "/Users/dev/My Work".into(),
        ..base.clone()
    };
    state.set(vec![spaced.clone()]);
    assert_eq!(state.get(), [spaced]);

    let many = (0..MAX_FOLDER_QUESTIONS + 4).map(|n| HubFolderQuestion {
        operation_id: format!("operation-{n}"),
        ..base.clone()
    });
    let many: Vec<_> = many.collect();
    state.set(many.clone());
    assert_eq!(state.get().len(), MAX_FOLDER_QUESTIONS);
    assert_eq!(state.get()[0].operation_id, "operation-0");

    // Those of a server take none of the computer's room.
    let on_server = on_the_server();
    let servers = many.into_iter().map(|question| HubFolderQuestion {
        server: on_server.server.clone(),
        ..question
    });
    state.set(servers.chain([base.clone()]).collect());
    let (here, on_servers) = by_place(state.get());
    assert_eq!(here, [base]);
    assert_eq!(on_servers.len(), MAX_FOLDER_QUESTIONS);
}

fn on_the_server() -> HubFolderQuestion {
    let server = vector()["catalog"]["server_folder_questions"][0].clone();
    serde_json::from_value(server).unwrap()
}

/// A server names its starts itself, so one can have the name of the computer's
/// or of another server's. An answer goes where the phone said, or nowhere.
#[test]
fn an_answer_is_for_the_place_the_phone_showed() {
    let state = Arc::new(FolderQuestionState::default());
    let app = Arc::new(Answered::default());
    let questions = FolderQuestions::new(Arc::clone(&state), app.clone());
    let there = on_the_server();
    let here = HubFolderQuestion {
        server: None,
        ..there.clone()
    };
    let to = |server: Option<&str>| FolderAnswer {
        server: server.map(Into::into),
        ..serde_json::from_value(vector()["server_request"].clone()).unwrap()
    };
    let answered = |server| {
        questions
            .answer(&to(server), &phone(), &PhonePermission::always())
            .outcome
    };
    state.set(vec![there]);
    assert_eq!(answered(None), FolderAnswerOutcome::Stale);
    assert_eq!(answered(Some("ssh-other")), FolderAnswerOutcome::Stale);
    assert_eq!(
        answered(Some("ssh-build-box")),
        FolderAnswerOutcome::Trusted
    );
    state.set(vec![here]);
    assert_eq!(answered(Some("ssh-build-box")), FolderAnswerOutcome::Stale);
    assert_eq!(answered(None), FolderAnswerOutcome::Trusted);
    let given: Vec<_> = app
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|(it, _)| it.server.clone())
        .collect();
    assert_eq!(given, [Some("ssh-build-box".into()), None]);
}

/// An answer that differs in anything the phone showed, or that trusts for an
/// account that is gone, never reaches the app.
#[test]
fn only_the_question_that_is_served_can_be_answered() {
    let state = published();
    let app = Arc::new(Answered::default());
    let questions = FolderQuestions::new(Arc::clone(&state), app.clone());
    let answered = |answer: &FolderAnswer| {
        questions
            .answer(answer, &phone(), &PhonePermission::always())
            .outcome
    };
    let gone = &state.get()[1];
    let gone = FolderAnswer {
        operation_id: gone.operation_id.clone(),
        folder: gone.folder.clone(),
        provider_id: gone.provider_id.clone(),
        account: gone.account.clone(),
        server: None,
        trust: true,
    };
    for other in [
        FolderAnswer {
            operation_id: "operation-9".into(),
            ..answer()
        },
        FolderAnswer {
            folder: "/Users/dev/clients".into(),
            ..answer()
        },
        FolderAnswer {
            provider_id: "claude".into(),
            ..answer()
        },
        FolderAnswer {
            account: None,
            ..answer()
        },
        gone.clone(),
    ] {
        assert_eq!(answered(&other), FolderAnswerOutcome::Stale, "{other:?}");
    }
    assert!(app.0.lock().unwrap().is_empty());

    let end = FolderAnswer {
        trust: false,
        ..gone
    };
    for taken in [answer(), end] {
        assert_eq!(answered(&taken), FolderAnswerOutcome::Trusted);
    }
    state.clear();
    assert_eq!(answered(&answer()), FolderAnswerOutcome::Stale);
    assert_eq!(app.0.lock().unwrap().len(), 2);
}

/// The folders are the owner's. A team member's device gets no list from the hub
/// that has the questions; on the members' link nobody gets one
/// (`a_members_token_reads_no_list_on_the_team_link`).
#[test]
fn a_team_member_is_served_no_folder_question() {
    let questions = FolderQuestions::new(published(), Arc::new(Answered::default()));
    let hub = TestHub::start(|services| services.asking_folders(questions));
    let member = format!("dk1.mdev-1.{}", "07".repeat(32));
    let hello = dure_hub_protocol::hello::encode_hello_for(&member, HubRequest::Catalog).unwrap();
    let mut heard = Vec::new();
    // Cut off or closed in order: either way it has said all it will.
    let _ = std::io::Read::read_to_end(&mut hub.send(&hello), &mut heard);
    assert!(heard.is_empty(), "{}", String::from_utf8_lossy(&heard));
}

/// Over the real path: a paired phone's catalog carries the questions, and its
/// answer reaches the app with the name this hub knows the phone by. A hub
/// where no app publishes any says nothing of them and answers none.
#[test]
fn a_paired_phone_is_shown_the_questions_and_its_answer_reaches_the_app() {
    let app = Arc::new(Answered::default());
    let questions = FolderQuestions::new(published(), app.clone());
    let hub = TestHub::start(|services| services.asking_folders(questions));

    let mut stream = hub.ask(HubRequest::Catalog);
    let catalog = dure_hub_protocol::catalog::read(&mut stream).unwrap();
    assert_eq!(
        serde_json::to_value(&catalog.folder_questions).unwrap(),
        vector()["catalog"]["folder_questions"]
    );
    assert_eq!(catalog.server_folder_questions, [on_the_server()]);
    assert!(catalog.folder_answer);

    let request: HubRequest = serde_json::from_value(vector()["request"].clone()).unwrap();
    let mut stream = hub.ask(request.clone());
    let result = dure_hub_protocol::folder_question::read(&mut stream).unwrap();
    assert_eq!(result.outcome, FolderAnswerOutcome::Trusted);
    let answered = app.0.lock().unwrap();
    let [(given, by)] = answered.as_slice() else {
        panic!("{answered:?}");
    };
    assert_eq!(given, &answer());
    assert!(!by.device_id.is_empty() && !by.label.is_empty(), "{by:?}");

    let without = TestHub::start(|services| services);
    let mut stream = without.ask(HubRequest::Catalog);
    let catalog = dure_hub_protocol::catalog::read(&mut stream).unwrap();
    assert!(catalog.folder_questions.is_empty() && !catalog.folder_answer);
    assert!(catalog.server_folder_questions.is_empty());
    let mut stream = without.ask(request);
    assert!(dure_hub_protocol::folder_question::read(&mut stream).is_err());
}
