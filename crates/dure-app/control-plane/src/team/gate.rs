//! The gate the hub's team link asks (#1405): who a hello proves, and what
//! each frame of a session is answered (team contract D0, sections 3, 5,
//! 7 and 9). The hub carries the bytes, the order of the frames and the
//! clocks; every rule is the core's, and every request reaches an
//! organization through the [`TeamHost`].
//!
//! The hub calls the gate on its own connection threads, never on an async
//! runtime's worker, so the gate waits for the host there.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dure_phone_hub::team_gate::{
    Admission, MAX_WATCHED_BYTES, Reply, TeamCaller, TeamEvents, TeamGate, TeamHello, TeamKind,
    TeamPlace,
};
use dure_team::frame::{Cursor, FromHost, ToHost};
use dure_team::host::{JoinerFrame, Query, Refusal, Sent, speaks};
use dure_team::id::{ClientId, DeviceId, InviteId, OrgId, PrincipalId};
use dure_team::identity::{Credential, HostFingerprint, Session};
use dure_team::policy::MAX_PAGE;
use serde::Serialize;
use tokio::runtime::Handle;

use super::attested::SignedCommand;
use super::host::{Admitted, DeviceClass, Proven, TeamHost};
use super::watch::{Wake, watcher};

/// How long a cursor is taken after the host gave it (D0 9.2).
const CURSOR_LASTS_MS: i64 = 10 * 60 * 1_000;

/// The gate of the organizations this backend hosts.
pub(crate) struct Gate {
    host: Arc<TeamHost>,
    /// The hub's certificate as members pinned it: what their credentials
    /// sign over.
    fingerprint: HostFingerprint,
    runtime: Handle,
}

impl Gate {
    pub(crate) fn new(host: Arc<TeamHost>, fingerprint: HostFingerprint, runtime: Handle) -> Self {
        Self {
            host,
            fingerprint,
            runtime,
        }
    }
}

/// The least time a hello that proves nobody is answered in, counted from
/// when it was read. Whether an organization is hosted here, and whether a
/// device is on record, take different work; the host's silence must not
/// tell them apart (lead review of #1465).
pub(crate) const SILENCE_AFTER: Duration = Duration::from_millis(25);

impl TeamGate for Gate {
    fn admit(&self, hello: &TeamHello<'_>) -> Admission {
        let read = Instant::now();
        let admission = self.judge(hello);
        if matches!(admission, Admission::Unknown) {
            std::thread::sleep(SILENCE_AFTER.saturating_sub(read.elapsed()));
        }
        admission
    }

    fn hosted(&self) -> usize {
        self.host.hosted()
    }

    fn busy(&self, retry_after: Duration) -> Vec<u8> {
        let retry_after_ms = u64::try_from(retry_after.as_millis()).unwrap_or(u64::MAX);
        frame_bytes(&FromHost::<(), _>::Refused {
            document: Refusal::Busy { retry_after_ms },
        })
    }
}

impl Gate {
    /// Who a hello proves, as quickly as that can be told.
    fn judge(&self, hello: &TeamHello<'_>) -> Admission {
        let Ok(organization) = OrgId::new(hello.organization_id) else {
            return Admission::Unknown;
        };
        let Ok(credential) = Credential::parse(hello.token) else {
            return Admission::Unknown;
        };
        let session = Session {
            organization: organization.clone(),
            host: self.fingerprint,
            exported: *hello.session,
        };
        let joining = hello.kind == TeamKind::Join;
        let admitted =
            self.runtime
                .block_on(self.host.admit(&organization, credential, session, joining));
        let admitted = match admitted {
            Ok(Some(admitted)) => admitted,
            Ok(None) => return Admission::Unknown,
            // Only an organization hosted here gets this far: the store it
            // has could not be opened, read or written.
            Err(error) => {
                eprintln!("[team-gate] Could not judge a hello: {error}");
                return Admission::NotJudged;
            }
        };
        let connection = Connection {
            host: Arc::clone(&self.host),
            runtime: self.runtime.clone(),
            organization,
        };
        Admission::Admitted(match admitted {
            Admitted::Device {
                principal,
                device,
                uses,
                class,
            } => Box::new(Member {
                connection,
                principal,
                device,
                uses,
                place: match class {
                    DeviceClass::Member => TeamPlace::Member,
                    DeviceClass::Waiting => TeamPlace::Waiting,
                    DeviceClass::Removed => TeamPlace::Removed,
                },
                kind: hello.kind,
                refused: None,
            }),
            Admitted::Invite { invite, joining } => Box::new(Joiner {
                connection,
                invite,
                joining,
                refused: None,
            }),
        })
    }
}

/// What every caller of one connection shares.
#[derive(Clone)]
struct Connection {
    host: Arc<TeamHost>,
    runtime: Handle,
    organization: OrgId,
}

/// A member's device, for one connection.
struct Member {
    connection: Connection,
    principal: PrincipalId,
    device: DeviceId,
    uses: u64,
    /// Whose places the connection takes.
    place: TeamPlace,
    /// What the session asked for.
    kind: TeamKind,
    /// Why the session went no further, once a call was refused: answered
    /// to every frame after, as the session is over.
    refused: Option<Refusal>,
}

impl Member {
    fn proven(&self) -> Proven {
        Proven {
            principal: self.principal.clone(),
            device: Some(self.device.clone()),
        }
    }

    /// Answers `refusal`, and every frame after with it.
    fn refuse(&mut self, refusal: Refusal) -> Reply {
        let answer = refused(&refusal);
        self.refused = Some(refusal);
        answer
    }
}

impl TeamCaller for Member {
    fn id(&self) -> &str {
        self.device.as_str()
    }

    fn place(&self) -> TeamPlace {
        self.place
    }

    /// The first frame, judged when it is asked for: the hub asks it only
    /// once the caller has a place, which may be a while after the hello.
    fn open(&mut self) -> Reply {
        if let Some(refusal) = &self.refused {
            return refused(refusal);
        }
        // A device's key opens no join. Its use was counted, and it is told
        // so: silence would count toward the app's offer to remove the
        // workspace (lead ruling, D0 3.4).
        if self.kind == TeamKind::Join {
            return self.refuse(Refusal::KindNotAllowed);
        }
        let connection = &self.connection;
        let greeted = connection.runtime.block_on(
            connection
                .host
                .greet(&connection.organization, self.proven()),
        );
        let opened = FromHost::<(), ()>::Open {
            uses: Some(self.uses),
        };
        match greeted {
            Ok(Ok(())) => frame(&opened),
            // On a query connection a device whose person is gone is let in
            // like any other, and its question is answered `revoked`: so
            // `members { after }` can bring it the log up to its removal (D0
            // addendum, 9.2). Anywhere else the first frame says so.
            Ok(Err(Refusal::Revoked { .. })) if self.kind == TeamKind::Query => frame(&opened),
            Ok(Err(refusal)) => self.refuse(refusal),
            Err(error) => unavailable(&error),
        }
    }

    fn query(&mut self, query: &[u8]) -> Reply {
        if let Some(refusal) = &self.refused {
            return refused(refusal);
        }
        let Ok(ToHost::Query { requires, document }) =
            serde_json::from_slice::<ToHost<Query>>(query)
        else {
            return refused(&not_read("query"));
        };
        if let Err(missing) = speaks(&requires) {
            return refused(&missing);
        }
        // The log is watched through a watch, behind a cursor only the host
        // can read. Asked as a question it would take and give raw log
        // numbers, which tell how much happened where the caller cannot see
        // (lead review of #1478, D0 9.3).
        if matches!(document, Query::Watch { .. }) {
            return refused(&Refusal::Unsupported);
        }
        let who = self.proven();
        let connection = &self.connection;
        let asked = connection.runtime.block_on(connection.host.ask(
            &connection.organization,
            who,
            document,
        ));
        match asked {
            Ok(Ok(answer)) => frame(&FromHost::<_, ()>::Answer { document: answer }),
            Ok(Err(refusal)) => refused(&refusal),
            Err(error) => unavailable(&error),
        }
    }

    fn command(&mut self, client_id: &str, command: &[u8], attestation: &[u8]) -> Reply {
        if let Some(refusal) = &self.refused {
            return refused(refusal);
        }
        let Ok(client_id) = ClientId::new(client_id) else {
            return refused(&not_read("client_id"));
        };
        let Ok(ToHost::Attestation(attestation)) =
            serde_json::from_slice::<ToHost<serde_json::Value>>(attestation)
        else {
            return refused(&not_read("attestation"));
        };
        // The device that signed in is the one that signs its commands.
        if attestation.device != self.device {
            return refused(&Refusal::InvalidSignature("attestation".into()));
        }
        let Ok(signed) = SignedCommand::read(client_id, command.to_vec(), attestation) else {
            return refused(&not_read("command"));
        };
        let connection = &self.connection;
        let ran = connection
            .runtime
            .block_on(connection.host.run_signed(&connection.organization, signed));
        match ran {
            Ok(Ok(reply)) => frame(&FromHost::<_, ()>::Reply { document: reply }),
            Ok(Err(refusal)) => refused(&refusal),
            Err(error) => unavailable(&error),
        }
    }

    fn commit(&mut self, _: &[u8]) -> Reply {
        refused(self.refused.as_ref().unwrap_or(&not_read("join")))
    }

    fn request(&mut self, _: &[u8]) -> Reply {
        refused(self.refused.as_ref().unwrap_or(&not_read("join")))
    }

    /// Starts a watch from the cursor in `watch`, judged when it is asked
    /// for: a device whose person is gone is told so at once.
    fn watch(&mut self, watch: &[u8]) -> Result<Box<dyn TeamEvents>, Vec<u8>> {
        if let Some(refusal) = &self.refused {
            return Err(refusal_bytes(refusal));
        }
        if self.kind != TeamKind::Watch {
            return Err(refusal_bytes(&not_read("watch")));
        }
        let Ok(ToHost::Watch { requires, cursor }) =
            serde_json::from_slice::<ToHost<serde_json::Value>>(watch)
        else {
            return Err(refusal_bytes(&not_read("watch")));
        };
        if let Err(missing) = speaks(&requires) {
            return Err(refusal_bytes(&missing));
        }
        let connection = &self.connection;
        let (host, organization) = (&connection.host, &connection.organization);
        let greeted = connection
            .runtime
            .block_on(host.greet(organization, self.proven()));
        match greeted {
            Ok(Ok(())) => {}
            Ok(Err(refusal)) => {
                let answer = refusal_bytes(&refusal);
                self.refused = Some(refusal);
                return Err(answer);
            }
            Err(error) => return Err(bytes_of(unavailable(&error))),
        }
        // A cursor this host gave this very device, less than ten minutes
        // ago, goes on where it was. Any other is no cursor of the
        // watcher's: it starts from now, and is told it missed some.
        let now_ms = host.now_ms();
        let watcher = watcher(organization, &self.principal, Some(&self.device));
        let kept = cursor.as_ref().and_then(|cursor| {
            let (seq, given_ms) = host.cursors().open_for(&watcher, cursor)?;
            let age = now_ms.checked_sub(given_ms)?;
            (0..CURSOR_LASTS_MS).contains(&age).then_some(seq)
        });
        let (after, gap) = match kept {
            Some(after) => (after, false),
            None => match connection.runtime.block_on(host.log_head(organization)) {
                Ok(head) => (head, cursor.is_some()),
                Err(error) => return Err(bytes_of(unavailable(&error))),
            },
        };
        Ok(Box::new(Watching {
            connection: connection.clone(),
            who: self.proven(),
            device: self.device.clone(),
            wake: host.wake(organization),
            after,
            gap,
            refused: None,
        }))
    }
}

/// One member's watch of an organization.
struct Watching {
    connection: Connection,
    who: Proven,
    device: DeviceId,
    wake: Arc<Wake>,
    /// Where the next page begins in the organization's log.
    after: u64,
    /// Whether the next page must say that entries were passed over.
    gap: bool,
    /// Why the watch ended, given again every time it is asked.
    refused: Option<Refusal>,
}

/// A page of a watch, as the member's app reads it: the core's page, with
/// the host's sealed cursor in place of the log's number.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Page<'a> {
    gap: bool,
    events: &'a [Sent],
    cursor: &'a Cursor,
    more: bool,
}

/// How many log entries a page asks for first. One that does not fit in
/// [`MAX_WATCHED_BYTES`] asks for half as many.
const PAGE_ENTRIES: usize = MAX_PAGE;

impl Watching {
    fn cursor(&self, seq: u64) -> Cursor {
        let connection = &self.connection;
        let now_ms = connection.host.now_ms();
        let organization = &connection.organization;
        connection.host.cursors().seal_for(
            &watcher(organization, &self.who.principal, Some(&self.device)),
            seq,
            now_ms,
        )
    }

    /// Ends the watch with `refusal`, here and every time after.
    fn end(&mut self, refusal: Refusal) -> Reply {
        let answer = refused(&refusal);
        self.refused = Some(refusal);
        answer
    }

    /// The next page with something to tell, if there is one now. Its
    /// events and where the watcher stands are read in one snapshot.
    fn page(&mut self) -> Result<Option<Reply>, Reply> {
        let mut entries = PAGE_ENTRIES;
        loop {
            let connection = &self.connection;
            let read = connection.runtime.block_on(connection.host.watch_page(
                &connection.organization,
                self.who.clone(),
                self.after,
                entries,
            ));
            let watched = match read {
                Ok(Ok(watched)) => watched,
                Ok(Err(refusal)) => return Err(self.end(refusal)),
                Err(error) => return Err(unavailable(&error)),
            };
            let gap = watched.gap || self.gap;
            if watched.events.is_empty() && !gap {
                // Nothing this watcher may see: it goes on past it.
                let passed = watched.next != self.after;
                self.after = watched.next;
                if passed && watched.more {
                    continue;
                }
                return Ok(None);
            }
            let cursor = self.cursor(watched.next);
            let page = Page {
                gap,
                events: &watched.events,
                cursor: &cursor,
                more: watched.more,
            };
            let bytes = frame_bytes(&FromHost::<_, ()>::Watched { document: page });
            if bytes.len() > MAX_WATCHED_BYTES {
                if entries == 1 {
                    // One entry alone is over the bound (D0 9.5).
                    return Err(self.end(Refusal::TooLarge));
                }
                entries = (entries / 2).max(1);
                continue;
            }
            self.after = watched.next;
            self.gap = false;
            return Ok(Some(Reply::Frame(bytes)));
        }
    }
}

impl TeamEvents for Watching {
    fn next(&mut self, wait: Duration) -> Reply {
        if let Some(refusal) = &self.refused {
            return refused(refusal);
        }
        let until = Instant::now() + wait;
        loop {
            // Read before the page, so that what is stored while it is read
            // wakes the wait below.
            let seen = self.wake.count();
            match self.page() {
                Ok(Some(page)) => return page,
                Ok(None) => {}
                Err(ended) => return ended,
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let cursor = self.cursor(self.after);
                return frame(&FromHost::<(), ()>::Quiet { cursor });
            }
            self.wake.wait_past(seen, left);
        }
    }
}

/// Whoever holds an invite's key, for one connection: they may join and do
/// nothing else.
struct Joiner {
    connection: Connection,
    invite: InviteId,
    /// Whether the session asks to join, the one kind an invite opens.
    joining: bool,
    /// Why the session goes no further, once its opening found it so:
    /// answered to every frame after.
    refused: Option<Refusal>,
}

impl Joiner {
    fn join(&self, sent: &[u8]) -> Reply {
        if let Some(refusal) = &self.refused {
            return refused(refusal);
        }
        let Ok(sent) = serde_json::from_slice::<JoinerFrame>(sent) else {
            return refused(&not_read("join"));
        };
        let connection = &self.connection;
        let joined = connection.runtime.block_on(connection.host.join(
            &connection.organization,
            self.invite.clone(),
            sent,
        ));
        match joined {
            Ok(Ok(answer)) => frame(&answer),
            Ok(Err(refusal)) => refused(&refusal),
            Err(error) => unavailable(&error),
        }
    }
}

impl TeamCaller for Joiner {
    fn id(&self) -> &str {
        self.invite.as_str()
    }

    fn place(&self) -> TeamPlace {
        TeamPlace::Join
    }

    /// Counts the session against the invite's ten, now that it has a
    /// place (D0 3.3).
    fn open(&mut self) -> Reply {
        let connection = &self.connection;
        let counted = connection.runtime.block_on(
            connection
                .host
                .open_invite(&connection.organization, self.invite.clone()),
        );
        let refusal = match counted {
            // Counted, and on a kind it may not ask for: told so.
            Ok(_) if !self.joining => Refusal::KindNotAllowed,
            Ok(Ok(())) => return frame(&FromHost::<(), ()>::Open { uses: None }),
            Ok(Err(refusal)) => refusal,
            Err(error) => return unavailable(&error),
        };
        let answer = refused(&refusal);
        self.refused = Some(refusal);
        answer
    }

    fn query(&mut self, _: &[u8]) -> Reply {
        refused(self.refused.as_ref().unwrap_or(&not_read("query")))
    }

    fn command(&mut self, _: &str, _: &[u8], _: &[u8]) -> Reply {
        refused(self.refused.as_ref().unwrap_or(&not_read("command")))
    }

    fn commit(&mut self, commit: &[u8]) -> Reply {
        self.join(commit)
    }

    fn request(&mut self, request: &[u8]) -> Reply {
        self.join(request)
    }

    fn watch(&mut self, _: &[u8]) -> Result<Box<dyn TeamEvents>, Vec<u8>> {
        Err(refusal_bytes(
            self.refused.as_ref().unwrap_or(&Refusal::KindNotAllowed),
        ))
    }
}

/// A frame of the host's.
fn frame(frame: &impl Serialize) -> Reply {
    Reply::Frame(frame_bytes(frame))
}

fn refused(refusal: &Refusal) -> Reply {
    Reply::Refused(frame_bytes(&FromHost::<(), _>::Refused {
        document: refusal,
    }))
}

/// A frame that is not what its place in the exchange needs.
fn not_read(what: &'static str) -> Refusal {
    Refusal::InvalidBody(what.into())
}

/// How long a device waits before it asks again an organization that could
/// not be reached.
const RETRY_AFTER_MS: u64 = 1_000;

/// The organization could not be reached just now: said as `busy` (D0 9.6),
/// so the session ends with a frame and the device backs off.
fn unavailable(error: &super::host::TeamHostError) -> Reply {
    eprintln!("[team-gate] Could not serve a member: {error}");
    refused(&Refusal::Busy {
        retry_after_ms: RETRY_AFTER_MS,
    })
}

/// The bytes of a `refused` frame.
fn refusal_bytes(refusal: &Refusal) -> Vec<u8> {
    bytes_of(refused(refusal))
}

fn bytes_of(reply: Reply) -> Vec<u8> {
    let (Reply::Frame(bytes) | Reply::Refused(bytes)) = reply;
    bytes
}

fn frame_bytes(frame: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(frame).expect("a frame is written as JSON")
}
