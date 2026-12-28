//! What the person decided for a project (#2846): they keep the answer they
//! gave on a question's card, and only they keep, read or take one away. An
//! agent learns it from the backend that names its project, when its
//! question waits.

mod support;

use dure_team::ask::{AskAnswer, AskOption, AskResponse, Question};
use dure_team::decision::{Decision, MAX_DECISIONS};
use dure_team::host::feature::PERSONAL_FEATURES;
use dure_team::host::{Acting, Answer, Caller, Command, HostFacts, Query, Refusal, Reply};
use dure_team::id::{ClientId, PrincipalId, ResourceId};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, Policy};
use support::world::{NOW, agent, conversation, home, org};

const PROJECT: &str = "/work/site/.git";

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
    let mut host = MemoryHost::empty(org("org-mina")).with_features(PERSONAL_FEATURES);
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

/// A choice of two, asked for `PROJECT`.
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
        project: Some(PROJECT.to_string()),
        ..Question::default()
    }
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

    fn post(&mut self, caller: &Caller, body: &str, command: impl FnOnce(&mut Command)) -> u64 {
        self.sent += 1;
        let mut post = Command::Post {
            conversation: self.dm.clone(),
            thread: None,
            body: body.to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: ClientId::new(format!("c-{}", self.sent)).expect("a client id"),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        };
        command(&mut post);
        match self.host.run(&self.policy, caller, &post) {
            Ok(Reply::Posted { seq, .. }) => seq,
            other => panic!("posted: {other:?}"),
        }
    }

    /// The agent asks `body` with `question`.
    fn asks(&mut self, body: &str, question: Question) -> u64 {
        let agent = self.agent();
        self.post(&agent, body, |post| {
            if let Command::Post { ask, .. } = post {
                *ask = Some(Box::new(question));
            }
        })
    }

    /// The person picks `option` on the card of the question at `seq`.
    fn chooses(&mut self, seq: u64, option: &str) -> u64 {
        let person = self.person();
        let option = option.to_string();
        self.post(&person, "", |post| {
            if let Command::Post { answers, .. } = post {
                *answers = Some(Box::new(dure_team::ask::Answers {
                    seq,
                    value: Some(AskAnswer::Select {
                        option_ids: vec![option],
                    }),
                }));
            }
        })
    }

    /// A question answered on its card, asked as `body`.
    fn answered(&mut self, body: &str) -> u64 {
        let asked = self.asks(body, choice());
        self.chooses(asked, "fresh");
        asked
    }

    fn keep(&mut self, caller: &Caller, seq: u64) -> Result<Reply, Refusal> {
        let keep = Command::KeepDecision {
            conversation: self.dm.clone(),
            seq,
        };
        self.host.run(&self.policy, caller, &keep)
    }

    fn remove(&mut self, caller: &Caller, number: u64) -> Result<Reply, Refusal> {
        let remove = Command::RemoveDecision { number };
        self.host.run(&self.policy, caller, &remove)
    }

    fn decisions(&self, caller: &Caller) -> Result<Vec<Decision>, Refusal> {
        let read = Query::Decisions {
            project: PROJECT.to_string(),
        };
        match self.host.ask(&self.policy, caller, &read)? {
            Answer::Decisions(decisions) => Ok(decisions),
            other => panic!("the decisions: {other:?}"),
        }
    }

    fn numbers(&self) -> Vec<u64> {
        let decisions = self.decisions(&self.person()).expect("read");
        decisions.iter().map(|decision| decision.number).collect()
    }
}

fn decided(number: u64) -> Result<Reply, Refusal> {
    Ok(Reply::Decided { number, left: None })
}

#[test]
fn the_person_keeps_an_answer_from_its_card_for_its_project() {
    let mut ws = workspace();
    let asked = ws.answered("The saved login can't be read.\nKeep the old tokens or start fresh?");
    let person = ws.person();
    assert_eq!(ws.keep(&person, asked), decided(1));
    let expected = Decision {
        number: 1,
        project: PROJECT.to_string(),
        question: "The saved login can't be read. Keep the old tokens or start fresh?".to_string(),
        answer: "Start fresh".to_string(),
        asked_by: ws.lead.clone(),
        decided_at_ms: NOW,
        conversation: ws.dm.clone(),
        seq: asked,
    };
    assert_eq!(ws.decisions(&person), Ok(vec![expected]));
    assert_eq!(ws.decisions(&ws.agent()), Err(Refusal::PersonOnly));
    assert_eq!(
        ws.keep(&person, asked),
        decided(1),
        "kept again, it is the same"
    );
    let elsewhere = Query::Decisions {
        project: "/work/other/.git".to_string(),
    };
    assert_eq!(
        ws.host.ask(&ws.policy, &person, &elsewhere),
        Ok(Answer::Decisions(Vec::new()))
    );
}

#[test]
fn only_the_person_keeps_or_takes_a_decision_away() {
    let mut ws = workspace();
    let asked = ws.answered("Which tokens?");
    let agent = ws.agent();
    assert_eq!(ws.keep(&agent, asked), Err(Refusal::PersonOnly));
    let person = ws.person();
    assert_eq!(ws.keep(&person, asked), decided(1));
    assert_eq!(ws.remove(&agent, 1), Err(Refusal::PersonOnly));
    assert_eq!(ws.numbers(), vec![1]);
    assert_eq!(ws.remove(&person, 1), Ok(Reply::Done));
    assert_eq!(ws.numbers(), Vec::<u64>::new());
    assert_eq!(ws.remove(&person, 1), Ok(Reply::Done), "gone already");
}

#[test]
fn only_an_answer_on_its_card_is_kept_never_a_permission() {
    let mut ws = workspace();
    let person = ws.person();
    let refused = |why: &str| -> Result<Reply, Refusal> {
        Err(Refusal::InvalidDecision(why.to_string().into()))
    };

    // Her own words, which settle the one open question, may say more than
    // it asked.
    let worded = ws.asks("Which tokens?", choice());
    ws.post(&person, "fresh, but keep the backup", |_| {});
    let settled = ws
        .host
        .message(&ws.dm, worded)
        .and_then(|message| message.ask);
    assert_eq!(settled.and_then(|ask| ask.settled_by), Some(worded + 1));
    assert_eq!(
        ws.keep(&person, worded),
        refused("not_answered_on_its_card")
    );

    let open = ws.asks("Which ones now?", choice());
    assert_eq!(ws.keep(&person, open), refused("not_answered_on_its_card"));

    let leave = Question {
        permission: true,
        ..choice()
    };
    let publish = ws.asks("Publish the notes now?", leave);
    ws.chooses(publish, "fresh");
    assert_eq!(ws.keep(&person, publish), refused("permission"));

    let nowhere = Question {
        project: None,
        ..choice()
    };
    let unplaced = ws.asks("Which tokens here?", nowhere);
    ws.chooses(unplaced, "fresh");
    assert_eq!(ws.keep(&person, unplaced), refused("no_project"));

    let agent = ws.agent();
    let plain = ws.post(&agent, "Done.", |_| {});
    assert_eq!(ws.keep(&person, plain), refused("not_a_question"));
}

#[test]
fn a_project_keeps_so_many_and_the_newest_pushes_the_oldest_out() {
    let mut ws = workspace();
    let person = ws.person();
    for n in 0..MAX_DECISIONS {
        let asked = ws.answered(&format!("Question {n}?"));
        assert!(matches!(
            ws.keep(&person, asked),
            Ok(Reply::Decided { left: None, .. })
        ));
    }
    let asked = ws.answered("One more?");
    let Ok(Reply::Decided { number, left }) = ws.keep(&person, asked) else {
        panic!("kept");
    };
    assert_eq!(number, 21);
    assert_eq!(
        left.map(|left| left.question),
        Some("Question 0?".to_string())
    );
    assert_eq!(ws.numbers(), (2..=21).collect::<Vec<_>>());
}

#[test]
fn a_number_is_never_given_twice() {
    let mut ws = workspace();
    let person = ws.person();
    let first = ws.answered("First?");
    let second = ws.answered("Second?");
    assert_eq!(ws.keep(&person, first), decided(1));
    assert_eq!(ws.keep(&person, second), decided(2));
    assert_eq!(ws.remove(&person, 2), Ok(Reply::Done));
    // An agent that read up to 2 still meets the newer one.
    let third = ws.answered("Third?");
    assert_eq!(ws.keep(&person, third), decided(3));
    assert_eq!(ws.numbers(), vec![1, 3]);
}
