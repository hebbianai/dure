//! What people do in a team organization, step by step on the app's real Rust
//! side: found one, invite, join, admit and chat. The scenarios that need
//! somebody in an organization start from here, with the real backend
//! (`e2e_tests`) or with a host in memory (`hostile_host_tests`).

use std::time::{Duration, Instant};

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{Command, Query, Reply};
use dure_team::id::{DeviceKind, OrgId, ResourceId, RoleName};
use dure_team::identity::JoinCode;
use dure_team::names::role;

use super::client::{host_fingerprint, DeviceClient};
use super::hosting::{self, Founding, HostingHub};
use super::join::{self, JoinState, Stage, Stepped};
use super::join_record::{self, InviteDraft, Sent};
use super::lock;
use super::membership::Reading;
use super::messages::{Shown, Target};
use super::pending::fresh_client_id;
use super::record::Kept;

use super::now_ms;

/// How often a step is tried again, as an app that waits does.
const AGAIN_AFTER: Duration = Duration::from_millis(100);

/// Asks `look` again until it gives something, as a person who waits does.
pub(super) fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(found) = look() {
            eprintln!("qa: {what}");
            return found;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(AGAIN_AFTER);
    }
}

/// Every file under `directory`, by its path below it.
pub(super) fn files_under(directory: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut waiting = vec![directory.to_path_buf()];
    while let Some(next) = waiting.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.is_dir() {
                waiting.push(path);
            } else {
                let below = path.strip_prefix(directory).unwrap();
                found.push(below.display().to_string());
            }
        }
    }
    found.sort();
    found
}

pub(super) fn current(client: &DeviceClient, organization: &OrgId) -> Kept {
    client
        .organizations
        .find(organization)
        .unwrap()
        .expect("the organization's record")
}

/// `owner`'s person, Ada, founds Harbor at `hub`, as Settings → Workspaces
/// does.
pub(super) fn found(owner: &DeviceClient, hub: &dyn HostingHub) -> OrgId {
    let founding = Founding {
        name: dure_team::host::FoundingName::Team("Harbor".into()),
        display_name: "Ada".into(),
        device_kind: DeviceKind::new("desktop").unwrap(),
        client_id: fresh_client_id().unwrap(),
    };
    let kept = hosting::found(owner, hub, &founding, hosting::seal_window()).unwrap();
    let organization = kept.joined().organization.clone();
    eprintln!("qa: Harbor is {organization}");
    // The team link registers once the hub has a route: Ada's first reading of
    // her log waits for it.
    until("Ada reads Harbor's log through the relay", || {
        matches!(owner.follow(&kept), Ok(Reading::Read { .. })).then_some(())
    });
    organization
}

/// An open channel of Ada's.
pub(super) fn channel(owner: &DeviceClient, organization: &OrgId, name: &str) -> ResourceId {
    let create = Command::CreateChannel {
        name: name.into(),
        visibility: Visibility::Open,
        client_id: fresh_client_id().unwrap(),
    };
    let kept = current(owner, organization);
    let (made, _) = owner
        .send_change(&kept, create, None, None, now_ms())
        .unwrap();
    let Reply::Conversation { id } = made.document else {
        panic!("a channel: {:?}", made.document);
    };
    id
}

/// A link Ada gives someone out of band, which takes them into
/// `conversations`.
pub(super) fn invite(
    owner: &DeviceClient,
    organization: &OrgId,
    conversations: Vec<ResourceId>,
) -> String {
    let kept = current(owner, organization);
    let draft = InviteDraft {
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations,
        expires_at_ms: now_ms() + 60 * 60 * 1_000,
    };
    let invited = owner
        .with_sealed_state(&kept, |state| {
            join_record::invite(owner, &kept, state, "Ada", draft, now_ms())
        })
        .unwrap()
        .unwrap();
    invited.link
}

/// A join under way on the device of whoever joins.
pub(super) struct Joins {
    pub(super) state: JoinState,
    pub(super) id: String,
}

impl Joins {
    /// Runs the three frames with the host, as `display_name`.
    pub(super) fn start(joiner: &DeviceClient, link: &str, display_name: &str) -> Self {
        let state = JoinState::default();
        let record = join::start(joiner, &join::Hub, &state, link, display_name, now_ms());
        let id = record.unwrap().id().to_owned();
        Self { state, id }
    }

    /// The joiner's app looks once at how its join stands.
    pub(super) fn step(&self, joiner: &DeviceClient) -> Option<Stepped> {
        join::step(joiner, &self.state, &self.id, now_ms()).ok()
    }

    /// Whether the joiner's app holds an answer and showed the host its random.
    pub(super) fn revealed(&self, joiner: &DeviceClient) -> bool {
        let record = joiner.organizations.find_joining(&self.id);
        record.is_ok_and(|record| {
            matches!(
                record.joining().stage,
                Stage::Answered { revealed: true, .. }
            )
        })
    }

    /// The code the joiner's app shows, once it shows one.
    pub(super) fn code(&self, joiner: &DeviceClient) -> Option<JoinCode> {
        let record = joiner.organizations.find_joining(&self.id).ok()?;
        record.joining().code()
    }
}

/// Ada's app looks once at who waits, and answers them (4.7 rule 1). Whether
/// anyone did.
pub(super) fn answer(owner: &DeviceClient, organization: &OrgId, sent: &Sent) -> Option<bool> {
    let kept = current(owner, organization);
    owner.follow(&kept).ok()?;
    let waiting = join_record::pending(owner, &kept).ok()?;
    let devices = owner.devices(&kept).ok()?;
    owner
        .with_sealed_state(&kept, |state| {
            let now = now_ms();
            join_record::answer_all(owner, &kept, state.log, &devices, &waiting, sent, now)
        })
        .ok()?
        .ok()?;
    Some(!waiting.is_empty())
}

/// Ada admits whoever showed their random, at the code her prompt shows.
pub(super) fn admit(owner: &DeviceClient, organization: &OrgId) -> Option<(Reply, JoinCode)> {
    let kept = current(owner, organization);
    owner.follow(&kept).ok()?;
    let waiting = join_record::pending(owner, &kept).ok()?;
    let join = waiting.into_iter().find(|join| join.random.is_some())?;
    let revealed = join.random?;
    let principal = join.request.statement.principal.clone();
    let host = host_fingerprint(&kept.joined().host.fingerprint).ok()?;
    let code = join_record::answered_by(&kept, &principal, now_ms())?
        .admitted(revealed)?
        .code(revealed, &host, organization, &kept.joined().root_key)?;
    let reply = owner
        .with_sealed_state(&kept, |state| {
            join_record::admit(owner, &kept, state, &join, now_ms())
        })
        .ok()?
        .ok()?;
    Some((reply, code))
}

/// Ada invites someone into `conversations`, they join as `name`, and she
/// admits them at the code both apps compute.
pub(super) fn join_harbor(
    owner: &DeviceClient,
    joiner: &DeviceClient,
    name: &str,
    organization: &OrgId,
    conversations: Vec<ResourceId>,
) -> Kept {
    let link = invite(owner, organization, conversations);
    let joins = Joins::start(joiner, &link, name);
    let sent = Sent::default();
    until(&format!("Ada's app answers {name}'s join"), || {
        answer(owner, organization, &sent)?.then_some(())
    });
    // Their app keeps the answer that holds, and shows the host its random.
    until(
        &format!("{name}'s app holds the answer and revealed"),
        || {
            joins.step(joiner)?;
            joins.revealed(joiner).then_some(())
        },
    );
    let their_code = joins.code(joiner).unwrap();
    let (admitted, adas_code) = until(&format!("Ada admits {name}"), || admit(owner, organization));
    assert!(matches!(admitted, Reply::Confirmed { .. }), "{admitted:?}");
    assert_eq!(their_code, adas_code, "both apps compute one code");

    // They say Ada heard the same number; their app joins once its own
    // certificate holds in the log it followed.
    join::confirm_match(joiner, &joins.state, &joins.id, |_, _| Ok(())).unwrap();
    let kept = until(&format!("{name}'s app holds Harbor"), || {
        if let Ok(Some(kept)) = joiner.organizations.find(organization) {
            return Some(kept);
        }
        matches!(joins.step(joiner)?, Stepped::Joined).then_some(())?;
        joiner.organizations.find(organization).ok().flatten()
    });
    assert_eq!(kept.joined().name, "Harbor");
    kept
}

/// Posts as a window does: it lists the conversations first, and the app signs.
pub(super) fn post(client: &DeviceClient, kept: &Kept, conversation: &ResourceId, body: &str) {
    reply(client, kept, conversation, None, body);
}

/// The same, under the message `thread` when it is a reply.
pub(super) fn reply(
    client: &DeviceClient,
    kept: &Kept,
    conversation: &ResourceId,
    thread: Option<&dure_team::conversation::Message>,
    body: &str,
) {
    let listed = client.conversations(kept, None, 50).unwrap().document;
    assert!(
        listed
            .items
            .iter()
            .any(|item| item.conversation.id == *conversation),
        "the conversation is listed"
    );
    let command = Command::Post {
        conversation: conversation.clone(),
        thread: thread.map(|root| root.seq),
        body: body.into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: fresh_client_id().unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let root = thread.map(|root| Target {
        author: root.author.clone(),
        client_id: root.client_id.clone(),
    });
    let (replied, _) = client
        .send_change(kept, command, None, root.as_ref(), now_ms())
        .unwrap();
    assert!(
        matches!(replied.document, Reply::Posted { .. }),
        "{:?}",
        replied.document
    );
}

/// What a window is shown of a conversation's timeline: each message checked
/// against the log this app followed. (author's display name, body).
pub(super) fn shown(
    client: &DeviceClient,
    kept: &Kept,
    conversation: &ResourceId,
) -> Vec<(String, String)> {
    shown_messages(client, kept, conversation)
        .into_iter()
        .map(|(name, message)| (name, message.body))
        .collect()
}

/// As [`shown`], with each message as the app checked it.
pub(super) fn shown_messages(
    client: &DeviceClient,
    kept: &Kept,
    conversation: &ResourceId,
) -> Vec<(String, dure_team::conversation::Message)> {
    let listed = client.conversations(kept, None, 50).unwrap().document;
    let listed = listed
        .items
        .into_iter()
        .find(|item| item.conversation.id == *conversation)
        .expect("the conversation is listed");
    let query = Query::Timeline {
        conversation: conversation.clone(),
        range: Range::After(0),
        limit: 50,
    };
    let messages = client.messages_page(kept, &query).unwrap().document;
    let checked = client
        .check_messages(kept, &listed.conversation, messages, None)
        .unwrap();
    named(client, kept, checked.shown)
}

/// Each message with the name the app shows beside it.
pub(super) fn named(
    client: &DeviceClient,
    kept: &Kept,
    shown: Vec<Shown>,
) -> Vec<(String, dure_team::conversation::Message)> {
    let followed = client.followed(kept).unwrap();
    let log = lock(&followed).log.clone();
    shown
        .into_iter()
        .map(|shown| match shown {
            Shown::Signed { message, author } => {
                use dure_team::identity::Membership as _;
                let name = log
                    .person(&author.principal)
                    .map(|person| person.member.display_name)
                    .unwrap_or_default();
                (name, message)
            }
            Shown::Agent { message } => ("an agent".into(), message),
            Shown::Removed { message } => ("removed".into(), message),
        })
        .collect()
}

/// Ada and Zoe in Harbor, mid-chat: what [`chatting`] leaves for a scenario to
/// go on from.
pub(super) struct Chat {
    pub(super) organization: OrgId,
    pub(super) plans: ResourceId,
    /// Zoe's record of Harbor, as her app kept it on joining.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) zoe: Kept,
}

/// Ada founds Harbor at `hub` and invites Zoe, Zoe joins, Ada admits her at the
/// code both apps compute, and both post in plans: each app shows both
/// messages, signed.
pub(super) fn chatting(owner: &DeviceClient, joiner: &DeviceClient, hub: &dyn HostingHub) -> Chat {
    let organization = found(owner, hub);
    let plans = channel(owner, &organization, "plans");
    let zoe = join_harbor(owner, joiner, "Zoe", &organization, vec![plans.clone()]);

    post(
        owner,
        &current(owner, &organization),
        &plans,
        "hello from Ada",
    );
    post(joiner, &zoe, &plans, "hello from Zoe");
    let expected = [
        ("Ada".to_owned(), "hello from Ada".to_owned()),
        ("Zoe".to_owned(), "hello from Zoe".to_owned()),
    ];
    for (whose, client) in [("Ada", owner), ("Zoe", joiner)] {
        let shows = until(&format!("{whose}'s app shows both messages"), || {
            let kept = current(client, &organization);
            client.follow(&kept).ok()?;
            let shown = shown(client, &kept, &plans);
            (shown.len() == 2).then_some(shown)
        });
        assert_eq!(shows, expected);
    }
    Chat {
        organization,
        plans,
        zoe,
    }
}
