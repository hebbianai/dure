//! A direct conversation is listed, and can be written in, only once this app
//! has its own ground for it: its person opened it, or a message in it
//! verified (D0 8.3; the lead's ruling on #1435). An agent's post is never one.

use dure_team::conversation::{dm_parties, ConversationKind, Visibility};
use dure_team::host::{Command, Reply};
use dure_team::id::{ClientId, PrincipalId};
use serde_json::{json, Value};

use super::super::test_host::*;
use super::*;

/// The direct conversation of this app's person and Ada, under `id`.
fn direct(id: &str, last_seq: u64) -> Conversation {
    Conversation {
        id: ResourceId::new(id).unwrap(),
        last_seq,
        ..conversation(ConversationKind::Dm)
    }
}

/// A page of messages, with whether more lie before it.
fn messages_on(messages: Vec<Message>, more: bool) -> Value {
    answered(Answer::Messages(MessagePage {
        messages,
        receipts: Vec::new(),
        agent_deliveries: Vec::new(),
        progress: None,
        more,
        following: None,
    }))
}

/// Lines whose words are not the ones signed, at `seq` and the number after
/// it: nobody's signature holds.
fn changed(organization: &Organization, at: &Conversation, seq: u64) -> Vec<Message> {
    [seq, seq + 1]
        .map(|seq| {
            let mut changed = signed(organization, at, organization.head(), seq, "hi", None);
            changed.body = "pay Mallory".into();
            changed
        })
        .to_vec()
}

/// A page of [`changed`] lines, with more before it.
fn nothing_verifies(organization: &Organization, at: &Conversation, seq: u64) -> Value {
    messages_on(changed(organization, at, seq), true)
}

fn ids(read: &ConversationsRead) -> Vec<&str> {
    read.items
        .iter()
        .map(|item| item.conversation.id.as_str())
        .collect()
}

/// The timeline reads among the calls since the host was last looked at:
/// each one's conversation and range, in order.
fn read_back(host: &TestHost) -> Vec<Value> {
    host.seen()
        .iter()
        .map(|seen| serde_json::from_slice::<Value>(&seen.frames[0]).unwrap()["document"].clone())
        .filter(|asked| asked["read"] == json!("timeline"))
        .map(|asked| json!([asked["conversation"], asked["range"]]))
        .collect()
}

fn said(at: &Conversation, client: &str) -> Command {
    Command::Post {
        conversation: at.id.clone(),
        thread: None,
        body: "hello".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new(client).unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

fn reply(reply: Reply) -> Value {
    json!({ "frame": "reply", "document": serde_json::to_value(reply).unwrap() })
}

/// The host's next answers, each numbered on from the calls before it.
struct Script<'h> {
    host: &'h TestHost,
    uses: u64,
}

impl<'h> Script<'h> {
    /// After `uses` calls.
    fn after(host: &'h TestHost, uses: u64) -> Self {
        Self { host, uses }
    }

    fn then(&mut self, ended: Value) {
        self.uses += 1;
        self.host.then(opens(self.uses, ended));
    }

    /// The host refuses the next call as `refused`.
    fn refuses(&mut self, refused: &str) {
        self.uses += 1;
        let frame = json!({ "frame": "refused", "document": { "refused": refused } });
        self.host
            .then(super::super::test_host::refused(self.uses, frame));
    }

    /// The host takes the next call, then it ends with no answer.
    fn ends_unanswered(&mut self) {
        self.uses += 1;
        self.host.then(Step {
            signs: true,
            opened: open(self.uses),
            ended: Err(dure_hub_client::HubClientError::ConnectionLost),
        });
    }
}

#[test]
fn a_direct_conversation_nothing_in_verifies_is_not_listed_nor_written_in() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let ada = direct("dm-ada", 10);
    let mut script = Script::after(&host, 1);
    script.then(listing(&[&ada]));
    let mut served = changed(&organization, &ada, 8);
    served.push(agents(&ada, 10, "hello"));
    script.then(messages_on(served, false));
    // An agent's post: the log as the host has it now says who is a person.
    script.then(page(&[]));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert!(read.items.is_empty(), "{:?}", read.items);
    assert_eq!(read.unchecked, std::slice::from_ref(&ada.id));
    assert_eq!(read.unasked, 0);
    // The app keeps the host's word on it, for what a watch tells of it, but
    // nobody is led to write there on that word alone.
    assert!(client.kept_conversation(kept, &ada.id).is_some());
    let wrote = client.send_change(kept, said(&ada, "c-1"), None, None, 99);
    assert_eq!(wrote.unwrap_err().error, ClientError::UnknownConversation);
    let read = client.timeline(kept, &ada.id, Range::Latest, 50);
    assert_eq!(read.unwrap_err().error, ClientError::UnknownConversation);
    assert_eq!(host.seen().len(), 4, "nothing was sent or read");
}

#[test]
fn a_direct_conversation_is_listed_once_a_message_in_it_verifies_and_stays_so() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let ada = direct("dm-ada", 10);
    let theirs = signed(&organization, &ada, organization.head(), 9, "hi", None);
    let mut script = Script::after(&host, 1);
    script.then(listing(&[&ada]));
    script.then(messages_on(vec![theirs], false));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(ids(&read), ["dm-ada"]);
    assert!(read.unchecked.is_empty());

    // The ground is the app's own now: listed again, nothing is read.
    script.then(listing(&[&ada]));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(ids(&read), ["dm-ada"]);
    assert_eq!(host.seen().len(), 4);
}

#[test]
fn the_app_reads_a_bounded_number_of_pages_back_for_a_message_that_verifies() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let mut script = Script::after(&host, 1);
    // Ada's verified line is on the last page the app reads.
    let ada = direct("dm-ada", 300);
    script.then(listing(&[&ada]));
    for page_back in 0..GROUND_PAGES as u64 - 1 {
        script.then(nothing_verifies(&organization, &ada, 299 - 2 * page_back));
    }
    let last = 299 - 2 * (GROUND_PAGES as u64 - 1);
    let theirs = signed(&organization, &ada, organization.head(), last, "hi", None);
    script.then(messages_on(vec![theirs], true));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(ids(&read), ["dm-ada"]);
    let mut ranges = vec![json!(["dm-ada", "latest"])];
    ranges
        .extend((0..GROUND_PAGES as u64 - 1).map(|n| json!(["dm-ada", { "before": 299 - 2 * n }])));
    assert_eq!(
        read_back(&host),
        ranges,
        "each page from before the one read"
    );

    // One more page would hold Kai's: the app does not read that far.
    let kai = direct("dm-kai", 300);
    script.then(listing(&[&ada, &kai]));
    for page_back in 0..GROUND_PAGES as u64 {
        script.then(nothing_verifies(&organization, &kai, 299 - 2 * page_back));
    }
    host.seen();
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(ids(&read), ["dm-ada"]);
    assert_eq!(read.unchecked, std::slice::from_ref(&kai.id));
    assert_eq!(read_back(&host).len(), GROUND_PAGES);
}

#[test]
fn a_listing_asks_of_a_bounded_number_and_keeps_each_answer_for_the_run() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let mut script = Script::after(&host, 1);
    let silent: Vec<Conversation> = (0..=GROUND_ASKS)
        .map(|n| direct(&format!("dm-{n}"), 10))
        .collect();
    // An empty one says so: nothing to read, and nothing to tell.
    let empty = direct("dm-empty", 0);
    let with_empty = |these: &[Conversation]| {
        let mut all: Vec<Conversation> = these.to_vec();
        all.push(empty.clone());
        listing(&all.iter().collect::<Vec<_>>())
    };
    let alone = |at: &Conversation| messages_on(changed(&organization, at, 8), false);

    script.then(with_empty(&silent));
    for at in &silent[..GROUND_ASKS] {
        script.then(alone(at));
    }
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert!(read.items.is_empty());
    assert_eq!(read.unchecked.len(), GROUND_ASKS);
    assert_eq!(read.unasked, 1);

    // Listed again, only the one not asked of yet is read.
    host.seen();
    script.then(with_empty(&silent));
    script.then(alone(&silent[GROUND_ASKS]));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.unchecked.len(), GROUND_ASKS + 1);
    assert_eq!(read.unasked, 0);
    let last = format!("dm-{GROUND_ASKS}");
    assert_eq!(read_back(&host), [json!([last, "latest"])]);

    // One with a newer message than when it was asked of is read again.
    let mut grown = silent.clone();
    grown[0].last_seq = 12;
    host.seen();
    script.then(with_empty(&grown));
    script.then(alone(&grown[0]));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.unchecked.len(), GROUND_ASKS + 1);
    assert_eq!(read_back(&host), [json!(["dm-0", "latest"])]);
}

#[test]
fn what_the_person_opens_creates_or_joins_is_held_as_they_made_it() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let mut script = Script::after(&host, 2);
    let me = kept.joined().principal.clone();
    let ada = PrincipalId::new(OWNER).unwrap();

    // Opened with Ada: the host gave only the id.
    let open = Command::OpenDm {
        with: ada.clone(),
        via: Some(general.id.clone()),
    };
    let id = ResourceId::new("dm-ada").unwrap();
    script.then(reply(Reply::Conversation { id: id.clone() }));
    client.send_change(kept, open, None, None, 99).unwrap();
    let opened = Conversation {
        id: id.clone(),
        kind: ConversationKind::Dm,
        visibility: Visibility::Private,
        parties: Some(dm_parties(&me, &ada)),
        name: None,
        last_seq: 5,
        purged_through: 0,
    };
    script.then(listing(&[&opened]));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(ids(&read), ["dm-ada"]);
    assert_eq!(host.seen().len(), 4, "listed with nothing read");

    // Created as a private channel, and joined as the open one it was
    // listed as.
    let create = Command::CreateChannel {
        name: "plans".into(),
        visibility: Visibility::Private,
        client_id: ClientId::new("c-plans").unwrap(),
    };
    let plans = ResourceId::new("plans").unwrap();
    script.then(reply(Reply::Conversation { id: plans.clone() }));
    client.send_change(kept, create, None, None, 99).unwrap();
    let join = Command::Join {
        conversation: general.id.clone(),
    };
    script.then(reply(Reply::Done));
    client.send_change(kept, join, None, None, 99).unwrap();

    // After a restart, a host that lists either as another place is told
    // apart: the memory holds them as the person made them.
    super::super::client::quit(&organization.member.organizations);
    let (host, again) = following(&organization);
    let as_open = Conversation {
        id: plans,
        ..conversation(ConversationKind::Channel)
    };
    let as_private = Conversation {
        visibility: Visibility::Private,
        ..general.clone()
    };
    Script::after(&host, 1).then(listing(&[&as_open, &as_private, &opened]));
    let read = again.conversations(kept, None, 50).unwrap().document;
    let told: Vec<_> = read
        .conflicting
        .iter()
        .map(|each| each.id.as_str())
        .collect();
    assert_eq!(told, ["plans", "general"]);
    assert_eq!(ids(&read), ["dm-ada"], "and what was opened stays listed");
}

/// What a watch page lets a window see: a conversation's id for each event
/// that tells of one, and each message shown.
fn seen_on_watch(shown: &EventsShown) -> Vec<String> {
    shown
        .events
        .iter()
        .map(|event| match event {
            ShownEvent::Other(Event::Conversation(conversation)) => {
                format!("conversation {}", conversation.id.as_str())
            }
            ShownEvent::Message { shown, place, .. } => {
                let shown = match shown {
                    Shown::Signed { message, .. } => format!("signed {}", message.seq),
                    other => format!("{other:?}"),
                };
                format!("{} {shown}", place.id.as_str())
            }
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_watch_tells_of_a_direct_conversation_once_a_message_in_it_verifies() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let watch = |events: Vec<Event>| {
        client
            .check_events(kept, events, &WatchStop::default())
            .unwrap()
    };
    let ada = direct("dm-ada", 10);
    let theirs =
        |at: &Conversation, seq| signed(&organization, at, organization.head(), seq, "hi", None);

    // Opened by Ada, then her agent writes: neither is a ground.
    let shown = watch(vec![Event::Conversation(ada.clone())]);
    assert!(shown.events.is_empty(), "{:?}", shown.events);
    Script::after(&host, 1).then(page(&[]));
    let shown = watch(vec![Event::Posted(agents(&ada, 11, "hello"))]);
    assert!(shown.events.is_empty(), "{:?}", shown.events);
    assert_eq!(shown.dropped, 1);
    assert!(shown.missing.is_empty(), "not a gap to read again");

    // A message that verifies is one: the window is told of the
    // conversation first.
    let shown = watch(vec![Event::Posted(theirs(&ada, 12))]);
    assert_eq!(
        seen_on_watch(&shown),
        ["conversation dm-ada", "dm-ada signed 12"]
    );
    let shown = watch(vec![Event::Posted(theirs(&ada, 13))]);
    assert_eq!(seen_on_watch(&shown), ["dm-ada signed 13"]);

    // Told of in the same page as its first message that verifies: once.
    let kai = direct("dm-kai", 10);
    let shown = watch(vec![
        Event::Conversation(kai.clone()),
        Event::Posted(theirs(&kai, 1)),
    ]);
    assert_eq!(
        seen_on_watch(&shown),
        ["conversation dm-kai", "dm-kai signed 1"]
    );

    // Told of after it, it is still told of first.
    let zed = direct("dm-zed", 10);
    let shown = watch(vec![
        Event::Posted(theirs(&zed, 5)),
        Event::Conversation(zed.clone()),
    ]);
    assert_eq!(
        seen_on_watch(&shown),
        ["conversation dm-zed", "dm-zed signed 5"]
    );
}

#[test]
fn a_page_read_back_is_checked_no_further_than_was_asked() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let mut script = Script::after(&host, 1);
    let ada = direct("dm-ada", 100);
    script.then(listing(&[&ada]));
    // Sixty where fifty were asked for: the newest fifty are checked, and the
    // next page is asked for from before them.
    let sixty = (41..=100)
        .flat_map(|seq| changed(&organization, &ada, seq).into_iter().take(1))
        .collect();
    script.then(messages_on(sixty, true));
    script.then(messages_on(Vec::new(), false));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.unchecked, std::slice::from_ref(&ada.id));
    assert_eq!(
        read_back(&host),
        [
            json!(["dm-ada", "latest"]),
            json!(["dm-ada", { "before": 51 }])
        ]
    );
}

#[test]
fn a_read_back_the_host_does_not_answer_waits_and_one_it_answers_wrongly_counts() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let mut script = Script::after(&host, 1);
    let [one, two] = ["dm-1", "dm-2"].map(|id| direct(id, 10));
    // No answer: nothing more is read now, and both wait.
    script.then(listing(&[&one, &two]));
    script.ends_unanswered();
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert!(read.unchecked.is_empty());
    assert_eq!(read.unasked, 2);
    assert_eq!(read_back(&host).len(), 1);

    // A host that says only that it is busy says nothing of it either.
    script.then(listing(&[&one, &two]));
    script.refuses("busy");
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert!(read.unchecked.is_empty());
    assert_eq!(read.unasked, 2);

    // An answer of another kind can't be read: that one holds something the
    // app can't check, and the next is read all the same.
    script.then(listing(&[&one, &two]));
    script.then(answered(Answer::Granted(Vec::new())));
    script.then(messages_on(changed(&organization, &two, 8), false));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.unchecked, [one.id.clone(), two.id.clone()]);
    assert_eq!(read.unasked, 0);

    // Kept for the run, the one answered wrongly too.
    host.seen();
    script.then(listing(&[&one, &two]));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.unchecked.len(), 2);
    assert!(read_back(&host).is_empty(), "nothing read again");
}
