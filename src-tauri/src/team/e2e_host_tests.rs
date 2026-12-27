//! What two real apps make of a real host over time, under pressure and after
//! its owner edited its database (#1435). Each scenario runs alone in a root of
//! its own, as those of the parent do.

use super::super::client::Failed;
use super::super::membership::Why;
use super::super::test_flows::{join_harbor, named};
use super::*;
use dure_hub_client::{HubAddress, HubPin};
use dure_relay::{DialRate, RelayLimits};
use dure_team::conversation::Range;
use dure_team_qa::scenarios::flood::{Flood, Strangers};
use sqlx::Connection as _;
use std::io::Write as _;
use std::net::{Shutdown, TcpStream};

/// How long this run's relay lets a connection say nothing, in seconds. The
/// deployed relay's 900 make the watch scenario a run of 19 minutes.
const IDLE_VARIABLE: &str = "DURE_QA_RELAY_IDLE_SECONDS";

/// Longer than a watching app waits between two pings, and little more.
const IDLE: Duration = Duration::from_secs(75);

/// The app's own watch stays on past the relay's idle cut, on one stream: the
/// app pings and the host says `quiet`. A post after that is told there, with
/// nothing missed.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn an_apps_quiet_watch_outlives_the_relays_idle_cut() {
    let idle = std::env::var(IDLE_VARIABLE).ok();
    let idle = idle.map_or(IDLE, |seconds| {
        Duration::from_secs(seconds.parse().expect("a number of seconds"))
    });
    let roots = Roots::checked();
    let chat = chatting_behind(
        &roots,
        relay_with(RelayLimits {
            pipe_idle: idle,
            ..RelayLimits::default()
        }),
    );
    let zoes = Told::new("Zoe");
    let stop = WatchStop::default();
    std::thread::scope(|scope| {
        let _stopping = Stops(vec![stop.clone()]);
        let began = Instant::now();
        scope.spawn(|| {
            chat.joiner
                .watch(&chat.zoe, &stop, &mut |news| zoes.hear(news))
        });
        until("Zoe's watch is on", || {
            (!zoes.gaps_since(began).is_empty()).then_some(())
        });
        let quiet = Instant::now();
        std::thread::sleep(idle * 5 / 4);
        assert_eq!(zoes.streams_since(began), 1, "one stream all along");
        let ada = current(&chat.owner, &chat.organization);
        post(&chat.owner, &ada, &chat.plans, "still there?");
        until("Zoe's watch tells of Ada's post", || {
            zoes.posted_since(quiet).then_some(())
        });
        assert_eq!(zoes.gaps_since(quiet), [false], "nothing missed");
        assert_eq!(zoes.streams_since(began), 1);
        eprintln!(
            "qa: quiet for {:?}, the relay cuts after {idle:?}",
            quiet.elapsed()
        );
    });
}

/// Strangers from many addresses, so many that the relay slows none of them
/// down, hold and redial the team's relay id as hard as they can. Two apps go on
/// chatting. A call of theirs may be lost, when its connection is the oldest
/// that has not proved itself yet; the app makes it again.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn two_apps_go_on_chatting_through_a_flood_from_many_addresses() {
    let relay = relay_with(RelayLimits {
        dial_rate: DialRate {
            burst: 1,
            every: Duration::ZERO,
        },
        ..RelayLimits::default()
    });
    chat_through_a_flood(relay, relay);
}

/// The same strangers from one address, behind a relay with the deployed one's
/// limits, which learns where a dial comes from as the deployed one does.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn two_apps_go_on_chatting_through_a_flood_from_one_address() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = listener.local_addr().unwrap();
    let limited = dure_relay::Relay::new().with_sources(dure_relay::Sources::ProxyHeader);
    let limited = Arc::new(limited);
    std::thread::spawn(move || dure_relay::serve(&listener, &limited));
    let [members, strangers] = [7, 8].map(|host| front(relay, [192, 0, 2, host]));
    let calls = chat_through_a_flood(members, strangers);
    assert!(calls.failed.is_empty(), "{:?}", calls.failed);
}

/// Stands where the deployed relay's proxy does: passes each connection on to
/// `relay`, and says first that it comes from `source`.
fn front(relay: SocketAddr, source: [u8; 4]) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    // A PROXY protocol version 2 header: the signature, a proxied TCP connection
    // over IPv4, and the 12 bytes of its two addresses and ports.
    let mut header = b"\r\n\r\n\0\r\nQUIT\n\x21\x11\x00\x0c".to_vec();
    header.extend(source);
    header.extend([198, 51, 100, 1, 0xc7, 0x38, 0x22, 0x53]);
    let pass = |mut from: TcpStream, mut to: TcpStream| {
        let _ = std::io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    };
    std::thread::spawn(move || {
        for near in listener.incoming().flatten() {
            let Ok(mut far) = TcpStream::connect(relay) else {
                continue;
            };
            if far.write_all(&header).is_err() {
                continue;
            }
            let (back_from, back_to) = (far.try_clone().unwrap(), near.try_clone().unwrap());
            std::thread::spawn(move || pass(near, far));
            std::thread::spawn(move || pass(back_from, back_to));
        }
    });
    address
}

/// Ada and Zoe, who reach their host by way of `relay`, write to each other
/// while strangers flood it by way of `strangers_relay`.
fn chat_through_a_flood(relay: SocketAddr, strangers_relay: SocketAddr) -> Calls {
    const ROUNDS: usize = 20;
    let roots = Roots::checked();
    let chat = chatting_behind(&roots, relay);
    let host = chat.zoe.joined().host.clone();
    let address = HubAddress {
        relay_endpoint: strangers_relay.to_string(),
        server_id: host.server_id,
        pin: HubPin::new(host.fingerprint).unwrap(),
    };
    let (adas, zoes) = (Told::new("Ada"), Told::new("Zoe"));
    let stops = [WatchStop::default(), WatchStop::default()];
    let mut calls = Calls::default();
    std::thread::scope(|scope| {
        let _stopping = Stops(stops.to_vec());
        let began = Instant::now();
        for (client, stop, told) in [
            (&chat.owner, &stops[0], &adas),
            (&chat.joiner, &stops[1], &zoes),
        ] {
            let kept = current(client, &chat.organization);
            scope.spawn(move || client.watch(&kept, stop, &mut |news| told.hear(news)));
        }
        until("both watches are on", || {
            let on = |told: &Told| !told.gaps_since(began).is_empty();
            (on(&adas) && on(&zoes)).then_some(())
        });

        let strangers = Strangers::start(&address, Duration::from_secs(20), Flood::default());
        strangers
            .settle(Instant::now() + Duration::from_secs(15))
            .expect("the flood is on");
        let flooded = Instant::now();
        let mut slowest = Duration::ZERO;
        for round in 0..ROUNDS {
            let (writes, reads) = match round % 2 {
                0 => (&chat.owner, &chat.joiner),
                _ => (&chat.joiner, &chat.owner),
            };
            let body = format!("line {round}");
            let sent = Instant::now();
            let kept = current(writes, &chat.organization);
            let posted = calls.count(writes.send_change(
                &kept,
                said(&chat.plans, &body),
                None,
                None,
                now_ms(),
            ));
            // A post the host did not take stays with the app, which sends it
            // again as it went.
            if posted.is_none() {
                until("the app sends what it kept", || {
                    calls.count_again(writes.send_all_again(&kept, &[]));
                    writes.all_unsent(&kept).unwrap().is_empty().then_some(())
                });
            }
            let kept = current(reads, &chat.organization);
            until("the other app shows it", || {
                let read = reads.timeline(&kept, &chat.plans, Range::Latest, 50);
                let read = calls.count(read)?.document;
                let lines = named(reads, &kept, read.checked.shown);
                lines
                    .iter()
                    .any(|(_, line)| line.body == body)
                    .then_some(())
            });
            slowest = slowest.max(sent.elapsed());
        }
        eprintln!(
            "qa: FLOOD {ROUNDS} lines in {:?}, the slowest {slowest:?}; {} of {} calls failed: {:?}",
            flooded.elapsed(),
            calls.failed.len(),
            calls.made,
            calls.failed
        );
        // A lost call is made again after a wait, on a machine that may be busy.
        assert!(slowest < Duration::from_secs(30), "{slowest:?}");
        for told in [&adas, &zoes] {
            assert_eq!(told.streams_since(began), 1, "{}'s watch stayed on", told.0);
            assert!(!told.gaps_since(flooded).contains(&true), "{}", told.0);
        }
        strangers.stop();
    });
    calls
}

/// The calls a scenario made, and how those that failed did.
#[derive(Default)]
struct Calls {
    made: usize,
    failed: Vec<String>,
}

impl Calls {
    fn count<T>(&mut self, called: Result<T, Failed>) -> Option<T> {
        self.made += 1;
        called
            .map_err(|failed| self.failed.push(format!("{:?}", failed.error)))
            .ok()
    }

    /// As [`Self::count`], for sending again what the app kept: a change the
    /// host did not answer this time either is a lost call too.
    fn count_again(&mut self, called: Result<Again, Failed>) {
        let again = self.count(called);
        if let Some(again) = again.filter(|again| again.unsent > 0) {
            self.failed.push(format!("{again:?}"));
        }
    }
}

/// A line in `conversation`, as a window hands it to the app.
fn said(conversation: &ResourceId, body: &str) -> Command {
    Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: body.into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: fresh_client_id().unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

/// Whoever runs the host's computer can edit its database. They put words in
/// Ada's mouth and give Kai another name in the membership log. Neither app
/// shows the words, not even Ada's own, and neither takes the log from there on.
/// With the database put back as it was, everything shows again.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn what_the_hosts_owner_writes_into_its_database_is_not_believed() {
    let roots = Roots::checked();
    let mut chat = chatting(&roots);
    let adas = current(&chat.owner, &chat.organization);
    let before = shown(&chat.joiner, &chat.zoe, &chat.plans);
    assert_eq!(shown(&chat.owner, &adas, &chat.plans), before);
    let kai = device(&roots, "kai");
    join_harbor(&chat.owner, &kai, "Kai", &chat.organization, Vec::new());

    let copy = chat.backend.store_copied(&roots, &chat.organization);
    chat.backend.edited(
        &roots,
        &chat.organization,
        &[
            "UPDATE message SET body = 'pay Mallory' WHERE body = 'hello from Ada'",
            "UPDATE membership SET entry = replace(entry, '\"Kai\"', '\"Ada\"') \
             WHERE seq = 3 AND instr(entry, '\"Kai\"') > 0",
        ],
    );
    let only_zoes = [("Zoe".to_owned(), "hello from Zoe".to_owned())];
    for (whose, client) in [("Ada", &chat.owner), ("Zoe", &chat.joiner)] {
        let kept = current(client, &chat.organization);
        let lines = until(&format!("{whose}'s app reads plans"), || {
            client.conversations(&kept, None, 50).ok()?;
            Some(shown(client, &kept, &chat.plans))
        });
        assert_eq!(lines, only_zoes, "{whose}'s app");
    }
    let read = chat.joiner.follow(&chat.zoe).unwrap();
    assert!(
        matches!(
            read,
            Reading::Broken {
                head: 2,
                why: Why::Entry(_)
            }
        ),
        "Zoe's app had not read of Kai yet: {read:?}"
    );
    // Ada's app let Kai in itself, and holds the entry as it was.
    let read = chat.owner.follow(&adas).unwrap();
    eprintln!("qa: Ada's app reads the edited log as {read:?}");
    // It stops at the changed entry, or sees another history: it neither
    // takes the log nor drops Harbor.
    assert!(
        matches!(
            read,
            Reading::Broken {
                why: Why::Entry(_),
                ..
            } | Reading::Conflict { .. }
        ),
        "{read:?}"
    );

    chat.backend.put_back(&roots, copy);
    for (whose, client, kept) in [
        ("Ada", &chat.owner, &adas),
        ("Zoe", &chat.joiner, &chat.zoe),
    ] {
        until(&format!("{whose}'s app reads the whole log"), || {
            matches!(client.follow(kept), Ok(Reading::Read { head: 3 })).then_some(())
        });
        let people = client.people(kept).unwrap();
        let mut names: Vec<_> = people
            .into_iter()
            .map(|person| person.member.display_name)
            .collect();
        names.sort();
        assert_eq!(names, ["Ada", "Kai", "Zoe"], "{whose}'s app");
        assert_eq!(shown(client, kept, &chat.plans), before, "{whose}'s app");
    }
}

/// An organization's store as it was at one moment, beside the live one.
pub(super) struct StoreCopy {
    store: PathBuf,
    copy: PathBuf,
}

impl Backend {
    fn store(roots: &Roots, organization: &OrgId) -> PathBuf {
        let hosted = roots.dure_home.join("team/hosted");
        hosted.join(organization.as_str())
    }

    /// Copies the store of `organization` as it is now, into a folder of its
    /// own. The backend stops for that and starts again on the same home, so
    /// that the copy is whole.
    pub(super) fn store_copied(&mut self, roots: &Roots, organization: &OrgId) -> StoreCopy {
        static COPIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let store = Self::store(roots, organization);
        let made = COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let copy = roots.home.join(format!("store-copy-{made}"));
        self.while_stopped(roots, || copied(&store, &copy));
        StoreCopy { store, copy }
    }

    /// Puts the store back to what it was when `copy` was made, as a backup
    /// does. What the backend took since is gone.
    pub(super) fn put_back(&mut self, roots: &Roots, copy: StoreCopy) {
        self.while_stopped(roots, || {
            std::fs::remove_dir_all(&copy.store).unwrap();
            copied(&copy.copy, &copy.store);
        });
    }

    /// Runs `statements` on the store of `organization`, as whoever has the
    /// host's computer can.
    fn edited(&mut self, roots: &Roots, organization: &OrgId, statements: &[&'static str]) {
        let file = Self::store(roots, organization).join("team.sqlite3");
        self.while_stopped(roots, || {
            tauri::async_runtime::block_on(async {
                let file = format!("sqlite://{}", file.display());
                let mut store = sqlx::SqliteConnection::connect(&file).await.unwrap();
                for statement in statements {
                    let edited = sqlx::query(*statement).execute(&mut store).await.unwrap();
                    assert_eq!(edited.rows_affected(), 1, "{statement}");
                }
                store.close().await.unwrap();
            });
        });
    }

    fn while_stopped(&mut self, roots: &Roots, change: impl FnOnce()) {
        let generation = self.generation(roots);
        self.stop("TERM");
        change();
        *self = Self::serve(roots, Some(&generation));
    }
}

/// Copies the files of `from` into `to`, a folder that is not there yet: a
/// file of another copy never stays beside them.
fn copied(from: &Path, to: &Path) {
    std::fs::create_dir(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        // `copy` keeps each file for its owner alone, as it was.
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// PR 4 of #1402, end to end: the host is restored from a copy made before
/// Ada admitted Kai, and Zoe, who never saw Kai, leaves on it, so the host
/// took another history than Ada's app followed. Ada's app tells Ada that
/// Kai's admission is Ada's to sign again; signed again, at Ada's press, Kai
/// is in once more for every app.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn an_owner_signs_again_what_a_restored_host_lost() {
    use super::super::membership::Reading;
    use super::super::sign_again::{SignedAgain, Unsigned};
    use super::super::went_back::OwnAgain;

    let roots = Roots::checked();
    let mut chat = chatting(&roots);
    let copy = chat.backend.store_copied(&roots, &chat.organization);
    let kai = device(&roots, "kai");
    join_harbor(&chat.owner, &kai, "Kai", &chat.organization, Vec::new());
    // Who is in, by a reading to the host's end first.
    let in_for = |client: &DeviceClient, kept: &Kept| {
        client.follow(kept).ok()?;
        client
            .people(kept)
            .ok()?
            .iter()
            .any(|person| person.member.display_name == "Kai" && !person.gone)
            .then_some(())
    };
    let adas = current(&chat.owner, &chat.organization);
    until("Ada's app has Kai in", || in_for(&chat.owner, &adas));

    chat.backend.put_back(&roots, copy);
    // Zoe's app never read Kai's admission: it reads the restored host to its
    // end, and Zoe's leave is that log's next entry.
    let zoes = current(&chat.joiner, &chat.organization);
    until("Zoe's app reads the restored host", || {
        matches!(chat.joiner.follow(&zoes), Ok(Reading::Read { .. })).then_some(())
    });
    chat.joiner
        .leave(&zoes, now_ms(), &fresh_client_id().unwrap())
        .unwrap();

    let adas = current(&chat.owner, &chat.organization);
    let told = until("Ada's app tells what is Ada's to sign again", || {
        chat.owner.follow(&adas).ok()?;
        match chat.owner.restored(&adas).ok()??.own? {
            OwnAgain::Sign { changes, .. } => Some(changes),
            _ => None,
        }
    });
    eprintln!("qa: Ada's app asks Ada to sign again: {told:?}");
    assert!(
        told.iter().any(|change| change.person.name == "Kai"),
        "{told:?}"
    );

    let mut fresh = || fresh_client_id().map_err(Failed::from);
    let signed = chat.owner.sign_again(&adas, &mut fresh).unwrap();
    assert_eq!(signed, SignedAgain::Done { signed: told.len() });
    until("Ada's app has Kai in again", || {
        chat.owner.follow(&adas).ok()?;
        in_for(&chat.owner, &adas)
    });
    let kais = current(&kai, &chat.organization);
    until("Kai's app reads itself in", || {
        matches!(kai.follow(&kais), Ok(Reading::Read { .. })).then_some(())
    });
    // Nothing is left to sign.
    assert_eq!(
        chat.owner.sign_again(&adas, &mut fresh).unwrap(),
        SignedAgain::Unsigned {
            signed: 0,
            why: Unsigned::Nothing
        }
    );
}

/// PR 3a and 4 of #1402: a host restored from a copy that only lacks the
/// end of Ada's log gets it back from Ada's app as it was, signed by whoever
/// signed it; nothing is Ada's to sign again, and Kai is in again.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn a_restored_host_gets_back_what_it_lost_without_signing_again() {
    use super::super::membership::Reading;
    use super::super::sign_again::{SignedAgain, Unsigned};
    use super::super::went_back::SendBack;

    let roots = Roots::checked();
    let mut chat = chatting(&roots);
    let copy = chat.backend.store_copied(&roots, &chat.organization);
    let kai = device(&roots, "kai");
    join_harbor(&chat.owner, &kai, "Kai", &chat.organization, Vec::new());
    let adas = current(&chat.owner, &chat.organization);
    chat.owner.follow(&adas).unwrap();

    chat.backend.put_back(&roots, copy);
    until("Ada's app finds the host behind", || {
        matches!(chat.owner.follow(&adas), Ok(Reading::Broken { .. })).then_some(())
    });
    // As the app's sender does, once its start is due.
    let later = Instant::now() + Duration::from_secs(60);
    until("Ada's app gives the host back what it lost", || {
        let turn = chat.owner.send_back(&adas, later).ok()?;
        chat.owner.follow(&adas).ok()?;
        (turn == SendBack::Done).then_some(())
    });
    assert!(matches!(chat.owner.follow(&adas), Ok(Reading::Read { .. })));
    let mut fresh = || fresh_client_id().map_err(Failed::from);
    assert_eq!(
        chat.owner.sign_again(&adas, &mut fresh).unwrap(),
        SignedAgain::Unsigned {
            signed: 0,
            why: Unsigned::Nothing
        }
    );
    let kais = current(&kai, &chat.organization);
    until("Kai's app reads itself in", || {
        matches!(kai.follow(&kais), Ok(Reading::Read { .. })).then_some(())
    });
}
