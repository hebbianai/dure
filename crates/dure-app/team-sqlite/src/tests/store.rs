use dure_team::admission::{Limit, LimitPlace};
use dure_team::audit::{Broken, seal, verify};
use dure_team::conversation::Message;
use dure_team::file::Received;
use dure_team::host::{
    Answer, Change, Command, Disk, Happened, Query, Refusal, Reply, Served, serve_command,
};
use dure_team::id::{AgentRef, ClientId, HomeId, KeystoreClass, LimitKind, OrgId, ResourceId};
use dure_team::notify::NotificationPref;
use dure_team::policy::{Attested, DenyReason};
use dure_team::resource::{ResourceRef, Scope};
use dure_team::retention::Retention;

use super::support::{
    Both, HARBOR, NOW, Runner, caller, channel, harbor, harbor_on, harbor_run_by, look, named, org,
    person_row, post, principal, quiet_ports, resource, run, set_row, sign, stored,
};
use crate::disk::Floors;
use crate::error::StoreError;
use crate::store::{Organization, Ports, TeamStore};

/// Makes `general` as Mina.
async fn general(store: &TeamStore) -> ResourceId {
    let made = store.run(caller("prn-mina", NOW), channel("general")).await;
    match made.expect("served") {
        Ok(Reply::Conversation { id }) => id,
        other => panic!("general is made: {other:?}"),
    }
}

/// Every row of every table, to see that nothing changed.
async fn contents(store: &TeamStore) -> Vec<String> {
    let all = store.with(|harbor| {
        let connection = &harbor.connection;
        let mut tables = connection
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .expect("the tables");
        let names: Vec<String> = tables
            .query_map([], |row| row.get(0))
            .expect("their names")
            .map(|name| name.expect("a name"))
            .collect();
        let mut rows = Vec::new();
        for name in names {
            let mut table = connection
                .prepare(&format!("SELECT * FROM {name}"))
                .expect("a table");
            let columns = table.column_count();
            let mut found = table.query([]).expect("its rows");
            while let Some(row) = found.next().expect("a row") {
                let values: Vec<rusqlite::types::Value> = (0..columns)
                    .map(|column| row.get(column).expect("a value"))
                    .collect();
                rows.push(format!("{name} {values:?}"));
            }
        }
        rows
    });
    all.await
}

/// A change list is stored whole or not at all, whatever stops it.
#[tokio::test]
async fn a_change_that_does_not_fit_takes_the_whole_request_with_it() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let general = general(&store).await;
    let on = resource("conversation", general.as_str());
    let fits = Change::AddRelation(person_row(
        "r-fits",
        "prn-theo",
        "conversation.member",
        on.clone(),
    ));
    let before = contents(&store).await;

    let elsewhere = ResourceRef {
        scope: Scope::Organization(OrgId::new("org-other").expect("an id")),
        ..on.clone()
    };
    let mut foreign_set = set_row(
        "r-set",
        "organization.member",
        "conversation.member",
        on.clone(),
    );
    if let dure_team::policy::Subject::Set(set) = &mut foreign_set.subject {
        set.object = elsewhere.clone();
    }
    let tail = look(&store, |facts| facts.audit_tail()).await;
    let tail = tail
        .expect("looked up")
        .expect("making a channel is recorded");
    let next = |seq, hash: &str| Change::Audit(seal(seq, hash, tail.record.clone()));
    let mut altered = seal(tail.seq + 1, &tail.hash, tail.record.clone());
    altered.record.at_ms += 1;
    let no_message = |seq| Change::EditMessage {
        conversation: general.clone(),
        seq,
        body: "nothing to edit".to_string(),
        edited_at_ms: NOW,
        signed: None,
    };
    let said = |seq, thread_root| {
        Change::AppendMessage(Box::new(Message {
            id: ResourceId::new("msg-unfit").expect("an id"),
            conversation: general.clone(),
            seq,
            thread_root,
            author: principal("prn-mina"),
            on_behalf_of: Vec::new(),
            body: "out of place".to_string(),
            mentions: Vec::new(),
            client_id: ClientId::new("p-unfit").expect("an id"),
            created_at_ms: NOW,
            edited_at_ms: None,
            deleted_at_ms: None,
            replies: 0,
            not_delivered: Vec::new(),
            reactions: Vec::new(),
            attachments: Vec::new(),
            device: None,
            sent_at_ms: None,
            signed: None,
        }))
    };
    let unfit = [
        // A message that is not the next one, and a reply to none.
        said(2, None),
        said(1, Some(7)),
        // Another organization's object, and another's set.
        Change::AddRelation(person_row(
            "r-1",
            "prn-theo",
            "conversation.member",
            elsewhere,
        )),
        Change::AddRelation(foreign_set),
        // The same row twice, and a row nobody wrote.
        fits.clone(),
        Change::RevokeRelation(person_row(
            "r-none",
            "prn-theo",
            "conversation.member",
            on.clone(),
        )),
        // Someone who is nobody here.
        Change::AddRelation(person_row(
            "r-2",
            "prn-nobody",
            "conversation.member",
            on.clone(),
        )),
        no_message(1),
        no_message(u64::MAX),
        // A limit at a place this build does not know: not one for all.
        Change::SetLimit {
            limit: LimitKind::new("member.alerts").expect("a limit"),
            place: LimitPlace::Unknown,
            to: Some(Limit {
                max: 1,
                window_ms: None,
            }),
        },
        // An audit entry out of its place, after another entry, or changed.
        next(tail.seq + 2, &tail.hash),
        next(tail.seq, &tail.hash),
        next(tail.seq + 1, &tail.previous_hash),
        Change::Audit(altered),
    ];
    for change in unfit {
        let refused = stored(&store, vec![fits.clone(), change.clone()]).await;
        assert!(refused.is_err(), "{change:?}");
        assert_eq!(contents(&store).await, before, "{change:?}");
    }
    stored(&store, vec![fits, next(tail.seq + 1, &tail.hash)])
        .await
        .expect("what fits is stored");
    assert_ne!(contents(&store).await, before);
}

/// What there are no tables for is not answered as if it had been stored.
#[tokio::test]
async fn a_request_for_what_is_not_kept_fails_and_stores_nothing() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let general = general(&store).await;
    let before = contents(&store).await;
    let mut at_home = caller("prn-mina", NOW);
    at_home.home = HomeId::new("home-mina").ok();
    // Managing the organization needs her there, and she is.
    at_home.context.attested = Attested::Present;
    let commands = [
        Command::RegisterAgent {
            agent: AgentRef::new("lead").expect("an agent"),
            managers: Vec::new(),
        },
        Command::Upload {
            conversation: general.clone(),
            name: "plan.png".to_string(),
            received: Received {
                media_type: "image/png".to_string(),
                bytes: 1,
                sha256: "0".repeat(64),
            },
            client_id: ClientId::new("u-1").expect("an id"),
        },
        Command::SetNotifications {
            conversation: None,
            to: Some(NotificationPref::default()),
        },
        Command::MutePerson {
            person: principal("prn-theo"),
            on: true,
        },
        Command::SetRetention {
            conversation: None,
            to: Some(Retention::default()),
        },
    ];
    for command in commands {
        let served = store.run(at_home.clone(), command.clone()).await;
        assert!(
            matches!(served, Err(StoreError::NotKept(_))),
            "{command:?}: {served:?}"
        );
    }
    // Messages are here to be found, so finding none would not be true.
    let search = Query::Search {
        text: "plan".to_string(),
        conversation: Some(general),
        before: None,
        limit: 5,
    };
    let served = store.ask(at_home, search).await;
    assert!(matches!(served, Err(StoreError::NotKept(_))), "{served:?}");
    assert_eq!(contents(&store).await, before);
}

/// An entry a newer build wrote names the form of its hash. Read as the form
/// this build knows, it would be called changed.
#[tokio::test]
async fn an_audit_entry_keeps_the_form_it_was_made_in() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    general(&store).await;
    let newer = "dure.team.audit/v3";
    store
        .with(move |harbor| {
            let connection = &harbor.connection;
            connection.execute("UPDATE audit SET form = ?1", [newer])
        })
        .await
        .expect("an entry of a newer build");
    let entries = look(&store, |facts| facts.audit_after(0, 9)).await;
    let entries = entries.expect("looked up");
    assert_eq!(entries[0].form, newer);
    assert_eq!(verify(&entries, None), Err(Broken::Form { seq: 1 }));
}

/// A lookup that fails could read as "no such row", and some of those mean
/// more is allowed. No answer is given and nothing is stored.
#[tokio::test]
async fn a_row_that_cannot_be_read_answers_nothing() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let general = general(&store).await;
    let served = run(
        &store,
        caller("prn-mina", NOW),
        post(&general, None, "hello"),
    )
    .await;
    assert!(served.expect("served").is_ok());
    let damage = |sql: &'static str| {
        store.with(move |harbor| harbor.connection.execute_batch(sql).expect("damaged"))
    };
    let timeline = Query::Timeline {
        conversation: general.clone(),
        range: dure_team::conversation::Range::Latest,
        limit: 5,
    };
    let edit = Command::Edit {
        conversation: general.clone(),
        seq: 1,
        body: "changed".to_string(),
        signed: None,
    };
    let cases = [
        "UPDATE message SET on_behalf_of = 'nobody'",
        "UPDATE message SET on_behalf_of = '[]', author = 'prn-mina', id = '../x'",
    ];
    for case in cases {
        damage(case).await;
        let before = contents(&store).await;
        let read = store.ask(caller("prn-mina", NOW), timeline.clone()).await;
        assert!(
            matches!(read, Err(StoreError::Corrupt { .. })),
            "{case}: {read:?}"
        );
        let written = run(&store, caller("prn-mina", NOW), edit.clone()).await;
        assert!(
            matches!(written, Err(StoreError::Corrupt { .. })),
            "{case}: {written:?}"
        );
        assert_eq!(contents(&store).await, before, "{case}");
    }
    // What does not touch the row is served as ever.
    damage("UPDATE message SET id = 'msg-again'").await;
    let read = store
        .ask(caller("prn-mina", NOW), timeline)
        .await
        .expect("served");
    assert!(matches!(read, Ok(Answer::Messages(page)) if page.messages.len() == 1));
}

#[tokio::test]
async fn a_full_disk_takes_nothing_that_adds_and_still_takes_things_away() {
    let mut both = Both::harbor().await;
    let mina = caller("prn-mina", NOW);
    let id = both.general().await;
    both.run(&mina, &post(&id, None, "before"))
        .await
        .expect("posted");

    let disk_with = |files, everything| {
        move |harbor: &mut Organization| harbor.floors = Floors { files, everything }
    };
    both.memory.set_disk(Disk::Low);
    both.store.with(disk_with(u64::MAX, 0)).await;
    both.run(&mina, &post(&id, None, "a low disk"))
        .await
        .expect("a team can still talk");

    both.memory.set_disk(Disk::Full);
    both.store.with(disk_with(u64::MAX, u64::MAX)).await;
    let more = post(&id, None, "a full disk");
    assert_eq!(both.run(&mina, &more).await, Err(Refusal::DiskLow));
    assert_eq!(
        both.run(&mina, &channel("more")).await,
        Err(Refusal::DiskLow)
    );
    let delete = Command::Delete {
        conversation: id.clone(),
        seq: 1,
        signed: None,
    };
    both.run(&mina, &delete).await.expect("deleted");

    both.memory.set_disk(Disk::Enough);
    both.store.with(disk_with(0, 0)).await;
    both.run(&mina, &more).await.expect("posted");
}

#[tokio::test]
async fn a_request_that_panics_stores_nothing_and_stops_nobody_else() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let before = contents(&store).await;
    let panics = store.serve(|host, _| -> Served<()> {
        let organization = host.facts.organization(host.organization);
        panic!("a fault of this request's own, having read {organization:?}");
    });
    let lost = panics.await;
    assert!(matches!(lost, Err(StoreError::Failed)), "{lost:?}");
    assert_eq!(contents(&store).await, before);
    general(&store).await;
}

/// Holds the store's thread until it is let go.
struct Held {
    let_go: std::sync::mpsc::Sender<()>,
    holding: tokio::task::JoinHandle<()>,
}

impl Held {
    async fn hold(store: &TeamStore) -> Self {
        let (let_go, held) = std::sync::mpsc::channel();
        let (holds, begins) = tokio::sync::oneshot::channel();
        let store = store.clone();
        let holding = tokio::spawn(async move {
            let wait = move |_: &mut Organization| {
                holds.send(()).expect("the test waits");
                held.recv().expect("let go");
            };
            store.with(wait).await;
        });
        begins.await.expect("held");
        Self { let_go, holding }
    }

    async fn let_go(self) {
        self.let_go.send(()).expect("held");
        self.holding.await.expect("finished");
    }
}

/// Waits a moment for something that cannot happen yet, and gives it up.
async fn gives_up<T>(waiting: impl Future<Output = T>) {
    let moment = std::time::Duration::from_millis(50);
    let given_up = tokio::time::timeout(moment, waiting).await;
    assert!(given_up.is_err(), "the thread was held");
}

#[tokio::test]
async fn a_request_nobody_waits_for_any_more_is_passed_over() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let held = Held::hold(&store).await;
    gives_up(store.run(caller("prn-mina", NOW), channel("given-up"))).await;
    held.let_go().await;
    // Served after it, so its turn has come and gone.
    general(&store).await;
    let found = look(&store, |facts| named(facts, "given-up")).await;
    assert_eq!(found.expect("looked up"), None);
}

/// A message whose author's connection broke is a message like any other:
/// whoever watches is woken and whoever it names is alerted.
#[tokio::test]
async fn what_is_stored_is_told_whether_or_not_anybody_waits_for_the_answer() {
    let directory = tempfile::tempdir().expect("a directory");
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    let id = general(&store).await;
    runner.told();

    // The request has begun when it is given up.
    let (begun, begins) = tokio::sync::oneshot::channel();
    let (go_on, goes_on) = std::sync::mpsc::channel();
    let message = post(&id, None, "hello");
    let asks = caller("prn-mina", NOW);
    let posting = store.serve(move |host, ids| {
        begun.send(()).expect("the test waits");
        goes_on.recv().expect("goes on");
        let message = sign(host.facts, &asks, message);
        serve_command(host, ids, &asks, &message)
    });
    tokio::select! {
        served = posting => panic!("served before it went on: {served:?}"),
        begins = begins => begins.expect("begun"),
    }
    go_on.send(()).expect("waiting");

    let read = look(&store, move |facts| facts.message(&id, 1)).await;
    assert!(read.expect("looked up").is_some(), "it is stored");
    let told = runner.told();
    let posted = |change: &Change| {
        matches!(
            change,
            Change::Log {
                happened: Happened::Posted { .. },
                ..
            }
        )
    };
    assert!(told.iter().any(posted), "{told:?}");
    // Nobody is told of what was not stored.
    let general = look(&store, |facts| named(facts, "general")).await;
    let general = general.expect("looked up").expect("general");
    let on = resource("conversation", general.as_str());
    let row = person_row("r-1", "prn-nobody", "conversation.member", on);
    let refused = stored(&store, vec![Change::AddRelation(row)]).await;
    assert!(refused.is_err());
    assert_eq!(runner.told(), []);
}

/// Whoever is told of what was stored can fail at it. It is stored, and
/// the request is answered.
#[tokio::test]
async fn a_fault_of_whoever_is_told_is_not_the_request_s() {
    let directory = tempfile::tempdir().expect("a directory");
    harbor(&directory).await.close().await.expect("closed");
    let ports = Ports {
        stored: Box::new(|stored| panic!("told of {} changes", stored.changes.len())),
        ..quiet_ports()
    };
    let store = TeamStore::open(directory.path(), org(HARBOR), ports).await;
    let store = store.expect("opened");
    let served = store.run(caller("prn-mina", NOW), channel("ops")).await;
    assert!(served.expect("served").is_ok());
}

#[tokio::test]
async fn closing_finishes_what_was_asked_before_and_stops_every_handle() {
    let directory = tempfile::tempdir().expect("a directory");
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    let held = Held::hold(&store).await;
    // Asked while the thread is held, in this order: a request, the close,
    // and a request too late.
    let run = |name: &'static str| {
        let store = store.clone();
        async move { store.run(caller("prn-mina", NOW), channel(name)).await }
    };
    let (before, closed, after) = tokio::join!(run("before"), store.clone().close(), async {
        let late = run("after");
        let (late, ()) = tokio::join!(late, held.let_go());
        late
    });
    before.expect("served").expect("made");
    closed.expect("closed");
    assert!(matches!(after, Err(StoreError::Closed)), "{after:?}");
    let late = run("late").await;
    assert!(matches!(late, Err(StoreError::Closed)), "{late:?}");
    assert!(matches!(store.close().await, Err(StoreError::Closed)));

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened again");
    let found = look(&store, |facts| {
        ["before", "after", "late"].map(|name| named(facts, name).is_some())
    });
    assert_eq!(found.await.expect("looked up"), [true, false, false]);
}

/// A device that keeps its keys in a plain file proves what one the system
/// binds them to proves only on a host started for a test (D0 section 7,
/// ruling 12). Anywhere else what it signs proves nothing, and creating a
/// channel, which needs that proof, is refused.
#[tokio::test]
async fn a_device_with_keys_in_a_file_proves_something_only_where_the_host_takes_test_keys() {
    for test_keys in [false, true] {
        let directory = tempfile::tempdir().expect("a directory");
        let ports = Ports {
            test_keys,
            ..Runner::default().ports()
        };
        let store = harbor_on(&directory, ports).await;
        let in_a_file = |harbor: &mut Organization| {
            let file = KeystoreClass::FILE;
            let moved = "UPDATE device SET keystore = ?1 WHERE id = 'dev-theo'";
            harbor.connection.execute(moved, [file])
        };
        assert_eq!(store.with(in_a_file).await.expect("served"), 1);
        let made = store.run(caller("prn-theo", NOW), channel("plans")).await;
        match (test_keys, made.expect("served")) {
            (false, Err(refused)) => {
                assert_eq!(refused, Refusal::from(DenyReason::NeedsAttestation));
            }
            (true, Ok(Reply::Conversation { .. })) => {}
            (_, other) => panic!("test keys {test_keys}: {other:?}"),
        }
    }
}
