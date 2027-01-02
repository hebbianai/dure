//! Questions (#2651, #2843): an agent asks its person in their direct
//! conversation, the person answers with a choice, the fields, a secret's
//! card or their own words, and the host keeps where each question stands,
//! so that every client shows the same.

mod support;

use dure_team::ask::{
    Answers, Ask, AskAnswer, AskField, AskOption, AskResponse, AskState, FieldValue,
    MAX_BY_AHEAD_MS, Question,
};
use dure_team::conversation::{ConversationKind, Message};
use dure_team::host::feature::PERSONAL_FEATURES;
use dure_team::host::{
    Acting, Answer, AskTo, Caller, Change, Command, HostFacts, MAX_OPEN_ASKS, Query, Refusal, Reply,
};
use dure_team::id::{ClientId, PrincipalId, ResourceId};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, Policy};
use support::world::{NOW, agent, conversation, home, org};

const MINA: &str = "org-mina";

struct Workspace {
    policy: Policy,
    host: MemoryHost,
    mina: PrincipalId,
    lead: PrincipalId,
    dm: ResourceId,
    sent: u64,
}

/// Mina's personal workspace, her agent `lead`, and their direct
/// conversation.
fn workspace() -> Workspace {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org(MINA)).with_features(PERSONAL_FEATURES);
    let founded = host
        .found_personal(&policy, NOW, "Personal")
        .expect("founded");
    let mina = founded.person;
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal: lead }) = host.run(&policy, &local(&mina), &register) else {
        panic!("her agent is registered");
    };
    let open = Command::OpenDm {
        with: lead.clone(),
        via: None,
    };
    let dm = conversation("dm-lead");
    let opened = host.run_naming(&policy, &local(&mina), &open, &dm);
    assert_eq!(opened, Ok(Reply::Conversation { id: dm.clone() }));
    Workspace {
        policy,
        host,
        mina,
        lead,
        dm,
        sent: 0,
    }
}

/// Mina, through her own backend.
fn local(person: &PrincipalId) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(home("home-mina")),
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    }
}

fn choice() -> Question {
    let option = |id: &str, label: &str| AskOption {
        id: id.to_string(),
        label: label.to_string(),
        description_markdown: None,
    };
    Question {
        response: Some(AskResponse::Select {
            options: vec![
                option("keep", "Keep the old tokens"),
                option("fresh", "Start fresh"),
            ],
            min_selections: 1,
            max_selections: 1,
        }),
        ..Question::default()
    }
}

fn fields() -> Question {
    Question {
        response: Some(AskResponse::Fields {
            fields: vec![AskField {
                id: "when".to_string(),
                label: "When should it go out?".to_string(),
                value: Some("Tomorrow".to_string()),
            }],
        }),
        ..Question::default()
    }
}

fn secret() -> Question {
    Question {
        response: Some(AskResponse::Secret {
            label: "Deploy key".to_string(),
            name: "DEPLOY_KEY".to_string(),
            command: "./deploy.sh --key \"$DEPLOY_KEY\"".to_string(),
            folder: "/work/site".to_string(),
        }),
        ..Question::default()
    }
}

fn chose(seq: u64, option: &str) -> Answers {
    Answers {
        seq,
        value: Some(AskAnswer::Select {
            option_ids: vec![option.to_string()],
        }),
    }
}

/// Where the question of message `seq` stands, and what answered it.
fn stands(ws: &Workspace, seq: u64) -> (AskState, Option<u64>) {
    let message = ws.message(seq);
    let ask = message.ask.expect("it asks");
    (ask.state, ask.settled_by)
}

impl Workspace {
    fn agent(&self) -> Caller {
        Caller {
            acting: Some(Acting {
                agent: self.lead.clone(),
                for_delivery: None,
            }),
            ..local(&self.mina)
        }
    }

    fn person(&self) -> Caller {
        local(&self.mina)
    }

    fn post(
        &mut self,
        caller: &Caller,
        body: &str,
        ask: Option<Question>,
        answers: Option<Answers>,
    ) -> Result<u64, Refusal> {
        self.post_in(caller, &self.dm.clone(), None, body, ask, answers)
    }

    fn post_in(
        &mut self,
        caller: &Caller,
        conversation: &ResourceId,
        thread: Option<u64>,
        body: &str,
        ask: Option<Question>,
        answers: Option<Answers>,
    ) -> Result<u64, Refusal> {
        self.sent += 1;
        let post = Command::Post {
            conversation: conversation.clone(),
            thread,
            body: body.to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: ClientId::new(format!("c-{}", self.sent)).expect("a client id"),
            ask: ask.map(Box::new),
            answers: answers.map(Box::new),
            replaces: None,
            signed: None,
        };
        match self.host.run(&self.policy, caller, &post)? {
            Reply::Posted { seq, .. } => Ok(seq),
            other => panic!("posted: {other:?}"),
        }
    }

    fn asks(&mut self, body: &str, question: Question) -> u64 {
        let agent = self.agent();
        self.post(&agent, body, Some(question), None)
            .expect("it asks")
    }

    /// A secret's question, as `dure secret run` asks it through the
    /// backend that will hold the value.
    fn asks_secret(&mut self, body: &str) -> u64 {
        let agent = self.agent();
        let asked = self.held(&agent, body, Some(secret()), None);
        asked.expect("it asks for a secret")
    }

    /// A post of the backend that holds its agents' secrets (#2843).
    fn held(
        &mut self,
        caller: &Caller,
        body: &str,
        ask: Option<Question>,
        answers: Option<Answers>,
    ) -> Result<u64, Refusal> {
        self.sent += 1;
        let post = Command::Post {
            conversation: self.dm.clone(),
            thread: None,
            body: body.to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: ClientId::new(format!("c-{}", self.sent)).expect("a client id"),
            ask: ask.map(Box::new),
            answers: answers.map(Box::new),
            replaces: None,
            signed: None,
        };
        match self.host.run_held(&self.policy, caller, &post)? {
            Reply::Posted { seq, .. } => Ok(seq),
            other => panic!("posted: {other:?}"),
        }
    }

    fn set_ask(&mut self, caller: &Caller, seq: u64, to: AskTo) -> Result<Reply, Refusal> {
        let set = Command::SetAsk {
            conversation: self.dm.clone(),
            seq,
            to,
        };
        self.host.run(&self.policy, caller, &set)
    }

    fn message(&self, seq: u64) -> Message {
        self.host.message(&self.dm, seq).expect("the message")
    }

    /// How many questions the person's list says wait in the conversation.
    fn asking(&self) -> usize {
        let read = Query::Recent {
            kinds: vec![ConversationKind::Dm],
            after: None,
            limit: 10,
        };
        let Ok(Answer::Recent(page)) = self.host.ask(&self.policy, &self.person(), &read) else {
            panic!("the list");
        };
        let row = page.items.iter().find(|row| row.conversation == self.dm);
        row.expect("listed").asking
    }
}

#[test]
fn a_choice_answers_the_question_in_the_words_of_its_option() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    assert_eq!(stands(&ws, asked), (AskState::Open, None));
    assert_eq!(ws.asking(), 1, "the row waits for an answer");

    let person = ws.person();
    let answer = ws.post(&person, "", None, Some(chose(asked, "fresh")));
    let answer = answer.expect("she chooses");
    let kept = ws.message(answer);
    assert_eq!(kept.body, "Start fresh", "the agent reads what she chose");
    assert_eq!(kept.answers, Some(chose(asked, "fresh")));
    let ask = ws.message(asked).ask.expect("it asks");
    assert_eq!(ask.state, AskState::Answered);
    assert_eq!(ask.settled_by, Some(answer));
    assert_eq!(ask.settled_at_ms, Some(NOW));
    assert_eq!(ws.asking(), 0);
}

#[test]
fn the_fields_answer_with_a_line_each() {
    let mut ws = workspace();
    let asked = ws.asks("When?", fields());
    let person = ws.person();
    let value = |text: &str| Answers {
        seq: asked,
        value: Some(AskAnswer::Fields {
            values: vec![FieldValue {
                id: "when".to_string(),
                value: text.to_string(),
            }],
        }),
    };
    let blank = ws.post(&person, "", None, Some(value("  ")));
    assert_eq!(blank, Err(Refusal::InvalidAnswer("empty".into())));
    let answer = ws.post(&person, "", None, Some(value(" Monday ")));
    let answer = answer.expect("she fills it in");
    assert_eq!(ws.message(answer).body, "When should it go out?: Monday");
    assert_eq!(stands(&ws, asked), (AskState::Answered, Some(answer)));
}

#[test]
fn a_forwarded_question_cannot_answer_an_open_request() {
    let mut ws = workspace();
    let asked = ws.asks("Shall I proceed?", Question::default());
    let person = ws.person();
    let post = Command::Post {
        conversation: ws.dm.clone(),
        thread: None,
        body: "Question from a teammate".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new("question-org-trial-1-0").expect("a client id"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    assert!(matches!(
        ws.host.run(&ws.policy, &person, &post),
        Err(Refusal::InvalidAnswer(_))
    ));
    assert_eq!(stands(&ws, asked), (AskState::Open, None));
    ws.post(&person, "No", None, None).expect("owner answers");
    assert!(ws.host.run(&ws.policy, &person, &post).is_ok());
}

#[test]
fn the_person_s_words_settle_the_one_open_question() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    let person = ws.person();
    let words = ws.post(&person, "neither, rotate them", None, None);
    let words = words.expect("she writes");
    let kept = ws.message(words);
    assert_eq!(kept.body, "neither, rotate them", "her words stay hers");
    let in_words = Answers {
        seq: asked,
        value: None,
    };
    assert_eq!(kept.answers, Some(in_words));
    assert_eq!(stands(&ws, asked), (AskState::Answered, Some(words)));

    // Asked in plain words, the same.
    let plain = ws.asks("Shall I go on?", Question::default());
    let yes = ws.post(&person, "yes", None, None).expect("she writes");
    assert_eq!(stands(&ws, plain), (AskState::Answered, Some(yes)));
}

#[test]
fn with_several_open_nothing_is_guessed_and_the_agent_says_which_was_answered() {
    let mut ws = workspace();
    let first = ws.asks("Which tokens?", choice());
    let second = ws.asks("When?", fields());
    let person = ws.person();
    let words = ws.post(&person, "fresh, and Monday", None, None);
    let words = words.expect("she writes");
    assert_eq!(ws.message(words).answers, None);
    assert_eq!(stands(&ws, first), (AskState::Open, None));
    assert_eq!(stands(&ws, second), (AskState::Open, None));
    assert_eq!(ws.asking(), 2);

    let agent = ws.agent();
    let by = AskTo::Answered { by: words };
    assert_eq!(ws.set_ask(&agent, first, by), Ok(Reply::Done));
    assert_eq!(stands(&ws, first), (AskState::Answered, Some(words)));
    assert_eq!(ws.set_ask(&agent, first, by), Ok(Reply::Done), "once");
    assert_eq!(ws.set_ask(&agent, second, by), Ok(Reply::Done));
    assert_eq!(ws.asking(), 0);

    // Words that name a question settle it, whichever else is open.
    let third = ws.asks("Which tokens now?", choice());
    let fourth = ws.asks("When now?", fields());
    let named = Answers {
        seq: fourth,
        value: None,
    };
    let words = ws
        .post(&person, "Friday", None, Some(named))
        .expect("she writes");
    assert_eq!(stands(&ws, fourth), (AskState::Answered, Some(words)));
    assert_eq!(stands(&ws, third), (AskState::Open, None));
}

#[test]
fn a_secret_is_never_answered_in_words() {
    let mut ws = workspace();
    let asked = ws.asks_secret("I need the deploy key.");
    let person = ws.person();
    let words = ws
        .post(&person, "here it is", None, None)
        .expect("she writes");
    assert_eq!(ws.message(words).answers, None);
    let named = Answers {
        seq: asked,
        value: None,
    };
    let words = ws.post(&person, "one moment", None, Some(named.clone()));
    let words = words.expect("she writes");
    assert_eq!(ws.message(words).answers, Some(named), "only a reference");
    assert_eq!(stands(&ws, asked), (AskState::Open, None));
    let agent = ws.agent();
    let by = AskTo::Answered { by: words };
    let not_in_words = Err(Refusal::InvalidAsk("not_in_words".into()));
    assert_eq!(ws.set_ask(&agent, asked, by), not_in_words);

    let declined = Answers {
        seq: asked,
        value: Some(AskAnswer::Secret { given: false }),
    };
    let answer = ws
        .post(&person, "", None, Some(declined))
        .expect("she declines");
    // Desktop and phone clients cut this exact ending to localize secret replies (#5305).
    assert_eq!(ws.message(answer).body, "Deploy key: not given");
    assert_eq!(stands(&ws, asked), (AskState::Answered, Some(answer)));
}

/// That a secret was given is said by the backend that holds it (#2843),
/// never by a client, and the backend says nothing else that way.
#[test]
fn only_the_backend_that_holds_it_says_a_secret_was_given() {
    let mut ws = workspace();
    let asked = ws.asks_secret("I need the deploy key.");
    let given = Answers {
        seq: asked,
        value: Some(AskAnswer::Secret { given: true }),
    };
    let person = ws.person();
    let refused = ws.post(&person, "", None, Some(given.clone()));
    let by_dure = Err(Refusal::InvalidAnswer("by_dure_secret_run".into()));
    assert_eq!(refused, by_dure);
    assert_eq!(stands(&ws, asked), (AskState::Open, None));

    let declined = Answers {
        seq: asked,
        value: Some(AskAnswer::Secret { given: false }),
    };
    let not_held = Err(Refusal::InvalidAnswer("not_held".into()));
    assert_eq!(ws.held(&person, "", None, Some(declined)), not_held);
    let agent = ws.agent();
    let as_agent = ws.held(&agent, "", None, Some(given.clone()));
    assert_eq!(as_agent, Err(Refusal::PersonOnly));

    let answer = ws.held(&person, "", None, Some(given)).expect("given");
    // Desktop and phone clients cut this exact ending to localize secret replies (#5305).
    assert_eq!(ws.message(answer).body, "Deploy key: given, once");
    assert_eq!(stands(&ws, asked), (AskState::Answered, Some(answer)));
}

/// A secret's card comes from `dure secret run` alone: asked any other way,
/// a client that can't draw it would invite the value as words (#2843).
#[test]
fn only_the_backend_that_holds_it_asks_for_a_secret() {
    let mut ws = workspace();
    let agent = ws.agent();
    let by_dure = Err(Refusal::InvalidAsk("by_dure_secret_run".into()));
    assert_eq!(ws.post(&agent, "?", Some(secret()), None), by_dure);
    let not_held = Err(Refusal::InvalidAsk("not_held".into()));
    assert_eq!(ws.held(&agent, "?", Some(choice()), None), not_held);
    let person = ws.person();
    let not_here = Err(Refusal::InvalidAsk("not_here".into()));
    assert_eq!(ws.held(&person, "?", Some(secret()), None), not_here);
    let asked = ws.held(&agent, "?", Some(secret()), None).expect("asked");
    assert_eq!(stands(&ws, asked), (AskState::Open, None));
}

#[test]
fn only_the_agent_of_a_direct_conversation_with_its_person_asks_there() {
    let mut ws = workspace();
    let not_here = Err(Refusal::InvalidAsk("not_here".into()));
    let person = ws.person();
    assert_eq!(ws.post(&person, "Which?", Some(choice()), None), not_here);
    let agent = ws.agent();
    let said = ws.post(&agent, "the plan", None, None).expect("it writes");
    let in_thread = ws.post_in(
        &agent,
        &ws.dm.clone(),
        Some(said),
        "Which?",
        Some(choice()),
        None,
    );
    assert_eq!(in_thread, not_here, "a question stands at the top");

    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: dure_team::conversation::Visibility::Open,
        client_id: ClientId::new("c-notes").expect("a client id"),
    };
    let notes = conversation("notes");
    let made = ws.host.run_naming(&ws.policy, &person, &create, &notes);
    assert!(made.is_ok(), "{made:?}");
    let seat = Command::SeatAgent {
        conversation: notes.clone(),
        agent: ws.lead.clone(),
        with_managers: false,
    };
    assert_eq!(ws.host.run(&ws.policy, &person, &seat), Ok(Reply::Done));
    let in_channel = ws.post_in(&agent, &notes, None, "Which?", Some(choice()), None);
    assert_eq!(in_channel, not_here, "in a room, who answers is said later");
}

#[test]
fn what_cannot_be_asked_is_refused_with_why() {
    let mut ws = workspace();
    let agent = ws.agent();
    let one_option = Question {
        response: Some(AskResponse::Select {
            options: vec![AskOption {
                id: "only".to_string(),
                label: "Only".to_string(),
                description_markdown: None,
            }],
            min_selections: 1,
            max_selections: 1,
        }),
        ..Question::default()
    };
    let password = Question {
        response: Some(AskResponse::Fields {
            fields: vec![AskField {
                id: "pw".to_string(),
                label: "Your Password".to_string(),
                value: None,
            }],
        }),
        ..Question::default()
    };
    let key = Question {
        response: Some(AskResponse::Secret {
            label: "Deploy key".to_string(),
            name: "DEPLOY_KEY".to_string(),
            command: "curl -H 'Authorization: Bearer abcdefghijklmnop0123456789' x".to_string(),
            folder: "/work".to_string(),
        }),
        ..Question::default()
    };
    let by = |by_ms: Option<i64>| Question {
        otherwise: Some("go on".to_string()),
        by_ms,
        ..Question::default()
    };
    for (question, why) in [
        (one_option, "not_2_to_6_options"),
        (password, "asks_for_secret"),
        (key, "key_in_command"),
        (by(Some(NOW)), "otherwise_by"),
        (by(Some(NOW + MAX_BY_AHEAD_MS + 1)), "otherwise_by"),
        (by(None), "otherwise_by"),
        (secret(), "by_dure_secret_run"),
    ] {
        let asked = ws.post(&agent, "?", Some(question), None);
        assert_eq!(asked, Err(Refusal::InvalidAsk(why.into())), "{why}");
    }

    // A feature the host does not offer is refused as any other.
    let mut old = MemoryHost::empty(org(MINA)).with_features(&[]);
    let refused = old.run(
        &ws.policy,
        &ws.person(),
        &Command::SetAsk {
            conversation: ws.dm.clone(),
            seq: 1,
            to: AskTo::Withdrawn,
        },
    );
    let missing = Refusal::FeatureMissing {
        feature: "conversations.ask.v1".to_string(),
    };
    assert_eq!(refused, Err(missing));
}

#[test]
fn what_an_agent_asks_shows_no_secret() {
    let mut ws = workspace();
    let leaked = Question {
        response: Some(AskResponse::Fields {
            fields: vec![AskField {
                id: "where".to_string(),
                label: "Which host?".to_string(),
                value: Some("https://me:hunter2hunter2@example.com".to_string()),
            }],
        }),
        ..Question::default()
    };
    let asked = ws.asks("Where?", leaked);
    let Some(AskResponse::Fields { fields }) =
        ws.message(asked).ask.expect("it asks").question.response
    else {
        panic!("fields");
    };
    let value = fields[0].value.as_deref().expect("a value");
    assert!(!value.contains("hunter2"), "{value}");
}

#[test]
fn a_conversation_holds_so_many_open_questions() {
    let mut ws = workspace();
    let first = ws.asks("Question 0?", Question::default());
    for number in 1..MAX_OPEN_ASKS {
        ws.asks(&format!("Question {number}?"), Question::default());
    }
    let agent = ws.agent();
    let more = ws.post(&agent, "One more?", Some(Question::default()), None);
    assert_eq!(more, Err(Refusal::InvalidAsk("too_many_open".into())));
    assert_eq!(ws.asking(), MAX_OPEN_ASKS);
    assert_eq!(ws.set_ask(&agent, first, AskTo::Withdrawn), Ok(Reply::Done));
    let more = ws.post(&agent, "One more?", Some(Question::default()), None);
    assert!(more.is_ok(), "{more:?}");
}

#[test]
fn an_answer_names_a_question_that_is_there_and_still_open() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    let agent = ws.agent();
    let said = ws
        .post(&agent, "a plain line", None, None)
        .expect("it writes");
    let person = ws.person();
    let refused = |why: &'static str| Err(Refusal::InvalidAnswer(why.into()));

    let gone = ws.post(&person, "", None, Some(chose(99, "fresh")));
    assert_eq!(gone, Err(Refusal::UnknownMessage));
    let plain = ws.post(&person, "", None, Some(chose(said, "fresh")));
    assert_eq!(plain, refused("not_a_question"));
    let unknown = ws.post(&person, "", None, Some(chose(asked, "other")));
    assert_eq!(unknown, refused("unknown_option"));
    let both = ws.post(&person, "and why", None, Some(chose(asked, "fresh")));
    assert_eq!(both, refused("words_and_value"));
    let from_agent = ws.post(&agent, "", None, Some(chose(asked, "fresh")));
    assert_eq!(from_agent, Err(Refusal::PersonOnly));
    let in_thread = ws.post_in(
        &person,
        &ws.dm.clone(),
        Some(said),
        "",
        None,
        Some(chose(asked, "fresh")),
    );
    assert_eq!(in_thread, refused("not_here"));

    // Words may say what they refer to, the agent's too.
    let refers = Answers {
        seq: said,
        value: None,
    };
    let reply = ws.post(&agent, "about that", None, Some(refers.clone()));
    let reply = reply.expect("it refers");
    assert_eq!(ws.message(reply).answers, Some(refers));
    assert_eq!(stands(&ws, asked), (AskState::Open, None));

    let answer = ws.post(&person, "", None, Some(chose(asked, "fresh")));
    answer.expect("she chooses");
    let again = ws.post(&person, "", None, Some(chose(asked, "keep")));
    assert_eq!(again, refused("settled"));
}

#[test]
fn a_question_and_a_chosen_answer_are_not_edited() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    let person = ws.person();
    let answer = ws.post(&person, "", None, Some(chose(asked, "fresh")));
    let answer = answer.expect("she chooses");
    let words = ws.post(&person, "thanks", None, None).expect("she writes");
    let edit = |seq: u64| Command::Edit {
        conversation: ws.dm.clone(),
        seq,
        body: "changed".to_string(),
        signed: None,
    };
    let agent = ws.agent();
    let refused = ws.host.run(&ws.policy, &agent, &edit(asked));
    assert_eq!(refused, Err(Refusal::InvalidAsk("not_edited".into())));
    let refused = ws.host.run(&ws.policy, &person, &edit(answer));
    assert_eq!(refused, Err(Refusal::InvalidAnswer("not_edited".into())));
    let edited = ws.host.run(&ws.policy, &person, &edit(words));
    assert_eq!(edited, Ok(Reply::Done));
}

#[test]
fn an_agent_says_what_became_of_a_question_of_its_own() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    let agent = ws.agent();
    let person = ws.person();
    let denied = ws.set_ask(&person, asked, AskTo::Withdrawn);
    assert!(matches!(denied, Err(Refusal::Denied(_))), "{denied:?}");
    assert_eq!(
        ws.set_ask(&agent, asked, AskTo::Unknown),
        Err(Refusal::Unsupported)
    );
    let said = ws
        .post(&agent, "a plain line", None, None)
        .expect("it writes");
    let not_a_question = Err(Refusal::InvalidAsk("not_a_question".into()));
    assert_eq!(ws.set_ask(&agent, said, AskTo::Withdrawn), not_a_question);
    let not_an_answer = Err(Refusal::InvalidAsk("not_an_answer".into()));
    let by_itself = AskTo::Answered { by: said };
    assert_eq!(ws.set_ask(&agent, asked, by_itself), not_an_answer);

    assert_eq!(ws.set_ask(&agent, asked, AskTo::Withdrawn), Ok(Reply::Done));
    assert_eq!(stands(&ws, asked), (AskState::Withdrawn, None));
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Withdrawn), Ok(Reply::Done));
    let settled = Err(Refusal::InvalidAsk("settled".into()));
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Open), settled);
    let answer = ws.post(&person, "", None, Some(chose(asked, "fresh")));
    assert_eq!(answer, Err(Refusal::InvalidAnswer("settled".into())));
}

/// A question that says what the agent goes on with passes once its time
/// has come, by its agent alone; the person may still choose after.
#[test]
fn a_question_passes_once_its_time_has_come() {
    let mut ws = workspace();
    let by = NOW + 60_000;
    let question = Question {
        otherwise: Some("I'll keep the old tokens".to_string()),
        by_ms: Some(by),
        ..choice()
    };
    let asked = ws.asks("Which tokens?", question);
    let at = |caller: Caller| Caller {
        context: Context {
            now_ms: by,
            ..caller.context
        },
        ..caller
    };
    let not_due = Err(Refusal::InvalidAsk("not_due".into()));
    assert_eq!(ws.set_ask(&ws.agent(), asked, AskTo::Passed), not_due);
    let person = ws.person();
    let denied = ws.set_ask(&at(ws.person()), asked, AskTo::Passed);
    assert!(matches!(denied, Err(Refusal::Denied(_))), "{denied:?}");

    let agent = at(ws.agent());
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Passed), Ok(Reply::Done));
    assert_eq!(stands(&ws, asked), (AskState::Passed, None));
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Passed), Ok(Reply::Done));
    let kept = ws.message(asked).ask.expect("the question");
    assert_eq!(kept.settled_at_ms, Some(by));
    assert_eq!(
        kept.question.otherwise.as_deref(),
        Some("I'll keep the old tokens")
    );
    assert_eq!(ws.asking(), 0);

    let answer = ws.post(&person, "", None, Some(chose(asked, "fresh")));
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(stands(&ws, asked).0, AskState::Answered);
}

/// One that passed still waits for the person on its card: its agent may
/// withdraw it, and the person's words in reply to it settle it (#2843).
#[test]
fn a_question_that_passed_is_withdrawn_or_settled_in_words() {
    let mut ws = workspace();
    let by = NOW + 60_000;
    let question = Question {
        otherwise: Some("I'll keep the old tokens".to_string()),
        by_ms: Some(by),
        ..choice()
    };
    let first = ws.asks("Which tokens?", question.clone());
    let second = ws.asks("Which branch?", question);
    let agent = Caller {
        context: Context {
            now_ms: by,
            ..ws.agent().context
        },
        ..ws.agent()
    };
    for asked in [first, second] {
        assert_eq!(ws.set_ask(&agent, asked, AskTo::Passed), Ok(Reply::Done));
    }
    assert_eq!(ws.set_ask(&agent, first, AskTo::Withdrawn), Ok(Reply::Done));
    assert_eq!(stands(&ws, first), (AskState::Withdrawn, None));

    let person = ws.person();
    let words = Answers {
        seq: second,
        value: None,
    };
    let reply = ws.post(&person, "the old ones, please", None, Some(words));
    let reply = reply.expect("she answers in words");
    assert_eq!(stands(&ws, second), (AskState::Answered, Some(reply)));
}

#[test]
fn a_question_settled_in_words_that_did_not_answer_it_opens_again() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    let person = ws.person();
    let back = ws.post(&person, "what do you mean?", None, None);
    let back = back.expect("she asks back");
    assert_eq!(stands(&ws, asked), (AskState::Answered, Some(back)));
    let agent = ws.agent();
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Open), Ok(Reply::Done));
    assert_eq!(stands(&ws, asked), (AskState::Open, None));
    assert_eq!(ws.asking(), 1);

    // One she chose is hers, while her choice stands.
    let answer = ws.post(&person, "", None, Some(chose(asked, "keep")));
    let answer = answer.expect("she chooses");
    let not_in_words = Err(Refusal::InvalidAsk("not_in_words".into()));
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Open), not_in_words);
    let delete = Command::Delete {
        conversation: ws.dm.clone(),
        seq: answer,
        signed: None,
    };
    assert_eq!(ws.host.run(&ws.policy, &person, &delete), Ok(Reply::Done));
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Open), Ok(Reply::Done));
}

#[test]
fn a_question_whose_words_are_gone_opens_again() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    let person = ws.person();
    let back = ws.post(&person, "what does it cost?", None, None);
    let back = back.expect("she asks back");
    let delete = Command::Delete {
        conversation: ws.dm.clone(),
        seq: back,
        signed: None,
    };
    assert_eq!(ws.host.run(&ws.policy, &person, &delete), Ok(Reply::Done));
    let agent = ws.agent();
    assert_eq!(ws.set_ask(&agent, asked, AskTo::Open), Ok(Reply::Done));
    assert_eq!(stands(&ws, asked), (AskState::Open, None));
}

/// What this build would write back of a newer kind has lost what it did
/// not read, so it is left as it was.
#[test]
fn a_question_of_a_newer_kind_is_kept_as_it_was_written() {
    let mut ws = workspace();
    let asked = ws.asks("Where?", Question::default());
    let newer: Ask = serde_json::from_value(serde_json::json!({
        "response": {"kind": "map", "pins": 3}, "state": "open"
    }))
    .expect("a newer question");
    ws.host.apply(vec![Change::SetAsk {
        conversation: ws.dm.clone(),
        seq: asked,
        ask: Box::new(newer.clone()),
    }]);
    let agent = ws.agent();
    let refused = ws.set_ask(&agent, asked, AskTo::Withdrawn);
    assert_eq!(refused, Err(Refusal::Unsupported));
    assert_eq!(ws.message(asked).ask, Some(newer));
    // It still waits, and words don't settle it.
    assert_eq!(ws.asking(), 1);
    let person = ws.person();
    let words = ws.post(&person, "here", None, None).expect("she writes");
    assert_eq!(ws.message(words).answers, None);
}

#[test]
fn deleting_a_question_takes_it_off_the_list() {
    let mut ws = workspace();
    let asked = ws.asks("Which tokens?", choice());
    assert_eq!(ws.asking(), 1);
    let delete = Command::Delete {
        conversation: ws.dm.clone(),
        seq: asked,
        signed: None,
    };
    let agent = ws.agent();
    assert_eq!(ws.host.run(&ws.policy, &agent, &delete), Ok(Reply::Done));
    assert_eq!(ws.message(asked).ask, None);
    assert_eq!(ws.asking(), 0);
    assert_eq!(ws.host.open_asks(&ws.dm, MAX_OPEN_ASKS), Vec::<u64>::new());
    let gone = ws.set_ask(&agent, asked, AskTo::Withdrawn);
    assert_eq!(gone, Err(Refusal::UnknownMessage));
}
