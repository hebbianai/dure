//! Newer versions of a file an agent sends its person (#4573): each replaces
//! the one before it, so there is one newest, which alone is left to read,
//! and every version stays as it was sent.

mod support;

use dure_team::ask::Question;
use dure_team::conversation::{ConversationKind, Message, Replaces};
use dure_team::file::Received;
use dure_team::host::feature::PERSONAL_FEATURES;
use dure_team::host::{Acting, Answer, Caller, Command, HostFacts, Query, Refusal, Reply};
use dure_team::id::{AttachmentId, ClientId, PrincipalId, ResourceId};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, Policy};
use support::world::{NOW, agent, conversation, home, org};

struct Workspace {
    policy: Policy,
    host: MemoryHost,
    mina: PrincipalId,
    lead: PrincipalId,
    dm: ResourceId,
    sent: u64,
}

fn workspace() -> Workspace {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org("org-mina")).with_features(PERSONAL_FEATURES);
    let mina = host
        .found_personal(&policy, NOW, "Personal")
        .expect("founded")
        .person;
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal: lead }) = host.run(&policy, &local(&mina), &register) else {
        panic!("her agent is registered");
    };
    let dm = conversation("dm-lead");
    let open = Command::OpenDm {
        with: lead.clone(),
        via: None,
    };
    host.run_naming(&policy, &local(&mina), &open, &dm)
        .expect("opened");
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

fn refused(why: &'static str) -> Result<u64, Refusal> {
    Err(Refusal::InvalidReplacement(why.into()))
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

    fn client(&mut self) -> ClientId {
        self.sent += 1;
        ClientId::new(format!("c-{}", self.sent)).expect("a client id")
    }

    fn file(&mut self, name: &str) -> AttachmentId {
        let upload = Command::Upload {
            conversation: self.dm.clone(),
            name: name.to_string(),
            received: Received {
                media_type: "image/png".to_string(),
                bytes: 8,
                sha256: "0".repeat(64),
            },
            client_id: self.client(),
        };
        match self.host.run(&self.policy, &self.agent(), &upload) {
            Ok(Reply::Uploaded { attachment }) => attachment,
            other => panic!("uploaded: {other:?}"),
        }
    }

    fn post(
        &mut self,
        caller: &Caller,
        files: Vec<AttachmentId>,
        ask: Option<Question>,
        replaces: Option<u64>,
    ) -> Result<u64, Refusal> {
        let post = Command::Post {
            conversation: self.dm.clone(),
            thread: None,
            body: "the plan".to_string(),
            mentions: Vec::new(),
            attachments: files,
            client_id: self.client(),
            ask: ask.map(Box::new),
            answers: None,
            replaces,
            signed: None,
        };
        match self.host.run(&self.policy, caller, &post)? {
            Reply::Posted { seq, .. } => Ok(seq),
            other => panic!("posted: {other:?}"),
        }
    }

    /// The agent sends `plan.png`, as a newer version of `replaces`.
    fn plan(&mut self, replaces: Option<u64>) -> Result<u64, Refusal> {
        let file = self.file("plan.png");
        self.post(&self.agent(), vec![file], None, replaces)
    }

    fn says(&mut self) -> u64 {
        self.post(&local(&self.mina.clone()), Vec::new(), None, None)
            .expect("she writes")
    }

    fn delete(&mut self, seq: u64) {
        let delete = Command::Delete {
            conversation: self.dm.clone(),
            seq,
            signed: None,
        };
        self.host
            .run(&self.policy, &self.agent(), &delete)
            .expect("deleted");
    }

    fn message(&self, seq: u64) -> Message {
        self.host.message(&self.dm, seq).expect("the message")
    }

    fn unread(&self) -> u64 {
        let read = Query::Recent {
            kinds: vec![ConversationKind::Dm],
            after: None,
            limit: 10,
        };
        match self.host.ask(&self.policy, &local(&self.mina), &read) {
            Ok(Answer::Recent(page)) => page.items[0].unread,
            other => panic!("the list: {other:?}"),
        }
    }
}

#[test]
fn whichever_version_is_named_the_newest_is_replaced() {
    let mut ws = workspace();
    let first = ws.plan(None).expect("sent");
    let second = ws.plan(Some(first)).expect("sent");
    let third = ws.plan(Some(first)).expect("sent");
    assert_eq!(
        ws.message(third).replaces,
        Some(Replaces {
            seq: second,
            first,
            earlier: 2,
        })
    );
    assert_eq!(ws.message(first).replaced_by, Some(second));
    assert_eq!(ws.message(second).replaced_by, Some(third));
    assert_eq!(ws.message(third).replaced_by, None, "one is the newest");
    // The versions before it stay as they were sent.
    assert_eq!(ws.message(first).body, "the plan");
    assert_eq!(ws.message(first).attachments.len(), 1);
}

#[test]
fn versions_nobody_read_count_as_one_unread_message() {
    let mut ws = workspace();
    let first = ws.plan(None).expect("sent");
    ws.plan(Some(first)).expect("sent");
    let third = ws.plan(Some(first)).expect("sent");
    assert_eq!(ws.unread(), 1);
    let read = Command::MarkRead {
        conversation: ws.dm.clone(),
        seq: first,
    };
    ws.host
        .run(&ws.policy, &local(&ws.mina), &read)
        .expect("read");
    assert_eq!(ws.unread(), 1, "the newest is still unread");
    let read = Command::MarkRead {
        conversation: ws.dm.clone(),
        seq: third,
    };
    ws.host
        .run(&ws.policy, &local(&ws.mina), &read)
        .expect("read");
    assert_eq!(ws.unread(), 0);
}

#[test]
fn a_newest_version_that_is_deleted_leaves_the_one_before_it() {
    let mut ws = workspace();
    let first = ws.plan(None).expect("sent");
    let second = ws.plan(Some(first)).expect("sent");
    let third = ws.plan(Some(second)).expect("sent");
    ws.delete(second);
    assert_eq!(ws.message(third).replaced_by, None);
    ws.delete(third);
    assert_eq!(
        ws.message(first).replaced_by,
        None,
        "it is the newest again"
    );
    let fourth = ws.plan(Some(first)).expect("sent");
    assert_eq!(ws.message(fourth).replaces.map(|it| it.seq), Some(first));
    assert_eq!(ws.message(first).replaced_by, Some(fourth));
}

#[test]
fn an_agent_replaces_only_its_own_message_with_files() {
    let mut ws = workspace();
    let hers = ws.says();
    let words = ws
        .post(&ws.agent(), Vec::new(), None, None)
        .expect("it writes");
    let file = ws.file("plan.png");
    let question = ws
        .post(&ws.agent(), vec![file], Some(Question::default()), None)
        .expect("it asks");
    let plan = ws.plan(None).expect("sent");

    assert_eq!(ws.plan(Some(hers)), refused("not_own"));
    assert_eq!(ws.plan(Some(words)), refused("carries_no_file"));
    assert_eq!(ws.plan(Some(question)), refused("a_question"));
    assert_eq!(ws.plan(Some(99)), Err(Refusal::UnknownMessage));
    let bare = ws.post(&ws.agent(), Vec::new(), None, Some(plan));
    assert_eq!(bare, refused("no_file"));
    let file = ws.file("plan.png");
    let asks = ws.post(
        &ws.agent(),
        vec![file],
        Some(Question::default()),
        Some(plan),
    );
    assert_eq!(asks, refused("asks_or_answers"));
    let person = local(&ws.mina);
    assert_eq!(
        ws.post(&person, Vec::new(), None, Some(plan)),
        refused("not_here"),
        "a person replaces nothing"
    );
    assert_eq!(ws.message(plan).replaced_by, None);
}

#[test]
fn a_file_sent_before_is_found_by_its_name() {
    let mut ws = workspace();
    let first = ws.plan(None).expect("sent");
    let second = ws.plan(None).expect("sent");
    let before = |name: &str, seq| ws.host.file_sent_before(&ws.dm, &ws.lead, name, seq);
    assert_eq!(before("plan.png", second), Some(first));
    assert_eq!(before("plan.png", second + 1), Some(second));
    assert_eq!(before("notes.md", second + 1), None);
    assert_eq!(before("plan.png", first), None);
}
