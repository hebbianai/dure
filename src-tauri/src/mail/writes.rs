//! The relay can propose or withdraw a call and collect its result. Only Work
//! can approve a call or save a rule. Credentials and rules stay on this desktop.
use super::accounts::{Accounts, Rule, Vault};
use super::server::{Request as Remote, Server};
use super::{
    access, mail_supported, oauth, relay, Action, Answer, ConnectionIdV1, Mail, Query, Result,
    Service, STORAGE,
};
use dure_app::app_sign_in::relay::{
    valid_tool_arguments, CustomToolResultV1, CustomToolV1 as Tool, ProjectV1 as Project,
    WriteCallerV1 as Caller,
};
use dure_app::AgentIdV1;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, Webview};

const CHECK_INTERVAL: Duration = Duration::from_secs(10);
const SHOW: Duration = Duration::from_secs(12);
const KEEP: Duration = Duration::from_secs(300);
const MAX_REQUESTS: usize = 32;
const HISTORY_PER_AGENT: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Choice {
    Deny,
    Once,
    Always,
}

pub(super) struct Relay {
    updates: bool,
}

// A socket can be replaced while Work is waiting. Only a current
// registration can accept a press. The grant itself belongs to Accounts.
pub(super) fn register(app: &AppHandle, updates: bool) -> Result<Arc<Relay>> {
    update(app, |requests| Ok(requests.register(updates)))
}

struct Proposal {
    remote: Option<Remote>,
    caller: Caller,
    project: Project,
    connection: ConnectionIdV1,
    revision: u64,
    updates: bool,
    name: String,
    address: String,
    host: String,
    tool: Tool,
    marks: Value,
    arguments: Value,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Status {
    Waiting,
    Sending,
    Allowed,
    Denied,
    Withdrawn,
    Disconnected,
    Reconnect,
    Refused,
    Changed,
    NoAccess,
    Uncertain,
}

struct Card {
    presented: bool,
    id: String,
    ticket: String,
    proposal: Arc<Proposal>,
    asked_ms: u64,
    repeat: bool,
    tool_changed: bool,
    rule_id: Option<String>,
    saved: Option<bool>,
    saving: bool,
    status: Status,
    ended: Option<(Instant, u64)>,
    result: Option<CustomToolResultV1>,
    collected: bool,
    notify: Option<relay::Check>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn nonce() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| STORAGE)?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

// Keep JSON escapes intact. Reveal directional overrides, zero-width marks
// and other non-printing characters even when they occur in a property name.
pub(super) fn visible(text: &str) -> String {
    static MARK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\p{M}").expect("Unicode mark"));
    static PICTOGRAPH: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\p{Extended_Pictographic}").expect("Unicode pictograph")
    });
    let emoji = |ch: char| !ch.is_ascii() && PICTOGRAPH.is_match(ch.encode_utf8(&mut [0; 4]));
    let mut shown = String::new();
    let mut chars = text.chars().peekable();
    let mut previous = None;
    let mut after_emoji = false;
    while let Some(ch) = chars.next() {
        let variation = ch == '\u{fe0f}'
            && (previous.is_some_and(emoji)
                || (matches!(previous, Some('0'..='9' | '#' | '*'))
                    && chars.peek() == Some(&'\u{20e3}')));
        let hidden = matches!(ch, '\u{034f}' | '\u{180b}'..='\u{180d}' | '\u{180f}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}');
        if hidden && !variation {
            shown.extend(ch.escape_unicode());
        } else if matches!(ch, '"' | '\'' | '\\' | '\n')
            || (!ch.is_ascii() && MARK.is_match(ch.encode_utf8(&mut [0; 4])))
            || (after_emoji && ch == '\u{200d}' && chars.peek().copied().is_some_and(emoji))
        {
            shown.push(ch);
        } else {
            shown.extend(ch.escape_debug());
        }
        after_emoji =
            emoji(ch) || (after_emoji && (variation || matches!(ch, '\u{1f3fb}'..='\u{1f3ff}')));
        previous = Some(ch);
    }
    shown
}

impl Card {
    fn view(&self) -> Value {
        let p = &self.proposal;
        json!({
            "remote":p.remote.as_ref().map(Remote::view),
            "id":self.id, "agentId":p.caller.agent, "projectId":p.project.id,
            "sessionId":p.caller.session.session_id,"workspaceId":p.caller.session.workspace_id,
            "host":p.host, "address":p.address, "name":visible(&p.name),
            "tool":p.tool.name, "description": if self.rule_id.is_none() { visible(&p.tool.description) } else { String::new() },
            "arguments":visible(&serde_json::to_string_pretty(&p.arguments).expect("JSON value")),
            "askedMs":self.asked_ms, "answeredMs":self.ended.map(|(_,ms)|ms),
            "status":self.status, "repeat":self.repeat,
            "toolChanged": self.tool_changed, "ruleId":self.rule_id, "saved":self.saved,
            "destructive": p.marks["destructiveHint"] != false,
        })
    }

    fn end(&mut self, status: Status) {
        if let Some(remote) = &self.proposal.remote {
            remote.finished();
        }
        if self.proposal.updates && !matches!(status, Status::Withdrawn | Status::Disconnected) {
            self.notify = nonce().ok().map(|id| {
                // Only pre-handoff failures become Changed or Reconnect.
                // A 401 from the call itself gets the ordinary notice.
                if matches!(status, Status::Changed | Status::Reconnect) {
                    relay::Check::Closed(id)
                } else {
                    relay::Check::Answered(id)
                }
            });
        }
        self.status = status;
        self.ended = Some((Instant::now(), now_ms()));
    }

    fn finish(&mut self, answer: Answer) {
        let status = match answer {
            Answer::ToolResult(result) => {
                self.result = Some(result);
                Status::Allowed
            }
            Answer::Refused(reason) => {
                self.result = Some(reason);
                Status::Refused
            }
            Answer::Reconnect => Status::Reconnect,
            Answer::Changed => Status::Changed,
            Answer::NoAccess => Status::NoAccess,
            _ => Status::Uncertain,
        };
        self.end(status);
    }

    fn withdraw(&mut self, retries: &mut BTreeMap<RetryKey, Retry>) {
        if self.status == Status::Waiting {
            self.end(Status::Changed);
        }
        // Service text belongs only to the grant that produced it.
        if self.result.take().is_some() {
            retries.insert(self.proposal.retry_key(), Retry::Paused);
        }
    }

    fn press(&mut self, approve: bool) -> Result<Option<Arc<Proposal>>> {
        if self.status != Status::Waiting {
            return Err("unavailable");
        }
        if !approve {
            self.end(Status::Denied);
            return Ok(None);
        }
        self.status = Status::Sending;
        Ok(Some(Arc::clone(&self.proposal)))
    }

    fn needs_notice(&self) -> bool {
        !self.collected
            && (!matches!(self.status, Status::Allowed | Status::Refused) || self.result.is_some())
    }

    fn belongs_to(&self, caller: &Caller, project: &Project, connection: &ConnectionIdV1) -> bool {
        let p = &self.proposal;
        &p.caller == caller && &p.project == project && &p.connection == connection
    }

    fn collect(
        &mut self,
        caller: &Caller,
        project: &Project,
        connection: &ConnectionIdV1,
    ) -> Answer {
        if !self.belongs_to(caller, project, connection) {
            return Answer::Uncertain;
        }
        self.collected = self.ended.is_some();
        // The decision survives a relay renewal. Only the service's data is
        // single-use and tied to the original grant.
        match self.status {
            Status::Denied => Answer::Declined,
            // A result lookup may arrive via an older backend after a restart.
            Status::Changed | Status::Withdrawn | Status::Disconnected => Answer::Changed,
            Status::Reconnect => Answer::Reconnect,
            Status::NoAccess => Answer::NoAccess,
            Status::Waiting | Status::Sending => Answer::Pending(self.ticket.clone()),
            Status::Refused => self
                .result
                .take()
                .map_or(Answer::Uncertain, Answer::Refused),
            Status::Allowed => self
                .result
                .take()
                .map_or(Answer::Uncertain, Answer::ToolResult),
            Status::Uncertain => Answer::Uncertain,
        }
    }
}

// One liveness check covers all tickets and denials for this requester.
#[derive(Clone, PartialEq, Eq)]
struct Scope {
    caller: Caller,
    project: Project,
    connection: ConnectionIdV1,
}

impl Scope {
    async fn ended(&self, updates: bool) -> bool {
        // The local Host may be gone before the backend can read its exit.
        let root = hmux_client::ProcessDescriptor {
            process_id: self.caller.pid,
            start_marker: self.caller.start_marker.clone(),
        };
        if matches!(
            hmux_client::probe_local_process_generation(&root),
            Ok(hmux_client::LocalProcessGenerationStatus::Absent)
        ) {
            return true;
        }
        updates
            && matches!(
                relay::check_write(
                    &self.caller,
                    &self.project,
                    &self.connection,
                    relay::Check::Waiting,
                )
                .await,
                Some(false)
            )
    }

    fn owns(&self, card: &Card) -> bool {
        card.belongs_to(&self.caller, &self.project, &self.connection)
    }
}

struct Conversation {
    scope: Scope,
    watch: Option<Remote>,
    denied: BTreeSet<[u8; 32]>,
}

type RetryKey = (AgentIdV1, ConnectionIdV1, Project, String);

enum Retry {
    Ready,
    Paused,
}

#[derive(Default)]
pub(super) struct Requests {
    conversations: Vec<Conversation>,
    cards: Vec<Card>,
    // Neither a ticket expiring nor a busy agent should erase a lost answer
    // warning or the record of a call the person did not press.
    retries: BTreeMap<RetryKey, Retry>,
    deliveries: Vec<(RetryKey, tokio::sync::oneshot::Receiver<()>)>,
    changed: BTreeSet<(ConnectionIdV1, Project, String)>,
    history: VecDeque<(AgentIdV1, Value)>,
    relay: Weak<Relay>,
}

enum Press {
    Offline,
    Denied,
    Send(Arc<Proposal>),
}

impl Requests {
    fn disconnect(&mut self) {
        self.relay = Weak::new();
        for card in self
            .cards
            .iter_mut()
            .filter(|c| c.status == Status::Waiting)
        {
            card.end(Status::Disconnected);
            card.notify = None;
        }
    }

    fn register(&mut self, updates: bool) -> Arc<Relay> {
        let relay = Arc::new(Relay { updates });
        self.relay = Arc::downgrade(&relay);
        relay
    }

    fn online(&self) -> bool {
        self.relay.strong_count() > 0
    }

    fn press(&mut self, id: &str, choice: Choice) -> Result<Press> {
        let online = self.online();
        let card = self
            .cards
            .iter_mut()
            .find(|c| c.id == id && c.presented && c.status == Status::Waiting)
            .ok_or("unavailable")?;
        if !online {
            return Ok(Press::Offline);
        }
        if (card.repeat || card.proposal.remote.is_some()) && choice == Choice::Always {
            return Err("unavailable");
        }
        if let Some(proposal) = card.press(choice != Choice::Deny)? {
            card.saving = choice == Choice::Always;
            return Ok(Press::Send(proposal));
        }
        let conversation = self
            .conversations
            .iter_mut()
            .find(|c| c.scope.owns(card))
            .ok_or("unavailable")?;
        conversation.denied.insert(card.proposal.denial_key());
        Ok(Press::Denied)
    }

    #[cfg(test)]
    fn insert(&mut self, proposal: Proposal) -> Result<(Answer, Option<Scope>)> {
        self.propose(proposal, None)
    }

    fn propose(
        &mut self,
        proposal: Proposal,
        rule: Option<&Rule>,
    ) -> Result<(Answer, Option<Scope>)> {
        let scope = Scope {
            caller: proposal.caller.clone(),
            project: proposal.project.clone(),
            connection: proposal.connection.clone(),
        };
        let conversation = self.conversations.iter_mut().find(|c| c.scope == scope);
        if conversation
            .as_ref()
            .is_some_and(|c| c.denied.contains(&proposal.denial_key()))
        {
            return Ok((Answer::Declined, None));
        }

        let same_agent = |c: &&Card| c.proposal.caller.agent == proposal.caller.agent;
        if self.cards.iter().filter(|c| c.ended.is_none()).count() >= MAX_REQUESTS
            || self
                .cards
                .iter()
                .filter(same_agent)
                .any(|c| c.ended.is_none())
        {
            return Err("unavailable");
        }
        // Release collected replies first, then the requester's own oldest
        // answer. A newcomer can still enter a full queue.
        if self.cards.len() >= 2 * MAX_REQUESTS {
            let index = self
                .cards
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let (at, _) = c.ended?;
                    Some(((!c.collected, !same_agent(&c), at), i))
                })
                .min()
                .ok_or("unavailable")?
                .1;
            let evicted = self.cards.remove(index);
            if evicted.result.is_some() {
                self.retries
                    .insert(evicted.proposal.retry_key(), Retry::Paused);
            }
        }
        // The relay finishes writing each reply before reading another request.
        // At most one receipt per single-use result can accumulate between proposals.
        for (key, mut receipt) in self.deliveries.drain(..) {
            if receipt.try_recv().is_err() {
                self.retries.insert(key, Retry::Paused);
            }
        }
        // A session replacement can make the very first ticket unreadable
        // even while the service call is still running.
        let repeat = matches!(
            self.retries
                .entry(proposal.retry_key())
                .or_insert(Retry::Ready),
            Retry::Paused
        );
        let rule_id = rule
            .filter(|r| proposal.remote.is_none() && !repeat && proposal.matches(r))
            .map(|r| r.id.clone());
        let remote = proposal.remote.clone();
        let ticket = nonce()?;
        self.cards.push(Card {
            presented: true,
            id: nonce()?,
            ticket: ticket.clone(),
            tool_changed: self.changed.remove(&(
                proposal.connection.clone(),
                proposal.project.clone(),
                proposal.tool.name.clone(),
            )),
            proposal: Arc::new(proposal),
            asked_ms: now_ms(),
            repeat,
            status: if rule_id.is_some() {
                Status::Sending
            } else {
                Status::Waiting
            },
            rule_id,
            saved: None,
            saving: false,
            ended: None,
            result: None,
            collected: false,
            notify: None,
        });
        // A session can outlive its SSH stream. Keep its denials, but check
        // liveness through the newest request, even if its ID was reused.
        let watch = match conversation {
            None => {
                self.conversations.push(Conversation {
                    scope: scope.clone(),
                    watch: remote,
                    denied: BTreeSet::new(),
                });
                Some(scope)
            }
            Some(c) if remote.is_some() => {
                c.watch = remote;
                Some(scope)
            }
            Some(_) => None,
        };
        Ok((Answer::Pending(ticket), watch))
    }

    // A server card can only be shown after its caller has a ticket.
    fn received(&mut self, ticket: &str, delivered: bool) {
        if let Some(i) = self
            .cards
            .iter()
            .position(|c| c.ticket == ticket && !c.presented)
        {
            if delivered
                && self.cards[i].status == Status::Waiting
                && self.cards[i]
                    .proposal
                    .remote
                    .as_ref()
                    .is_some_and(|r| !r.closed())
            {
                self.cards[i].presented = true;
            } else if let Some(remote) = &self.cards.remove(i).proposal.remote {
                remote.finished();
            }
        }
    }

    fn views(&self) -> Vec<Value> {
        self.history
            .iter()
            .map(|(_, view)| view.clone())
            .chain(
                self.cards
                    .iter()
                    .filter(|c| c.presented)
                    .filter(|c| {
                        c.ended
                            .is_none_or(|(at, _)| c.rule_id.is_none() && at.elapsed() < SHOW)
                    })
                    .map(Card::view),
            )
            .collect()
    }

    fn complete(
        &mut self,
        id: &str,
        answer: Option<Answer>,
        saved: Option<bool>,
        book: &Accounts<impl Vault>,
    ) -> Result<bool> {
        let card = self
            .cards
            .iter_mut()
            .find(|c| c.id == id && c.status == Status::Sending)
            .ok_or("unavailable")?;
        if let Some(answer) = answer {
            card.finish(answer);
        } else if card.proposal.remote.is_some() {
            card.end(Status::Disconnected);
        } else if card.rule_id.is_some() {
            card.end(Status::Changed);
        } else {
            card.status = Status::Waiting;
        }
        let p = &card.proposal;
        if card.status == Status::Uncertain {
            self.retries.insert(p.retry_key(), Retry::Paused);
        } else if card.repeat && matches!(card.status, Status::Allowed | Status::Refused) {
            self.retries.insert(p.retry_key(), Retry::Ready);
        }
        card.saving = false;
        let ended = card.ended.is_some();
        card.saved = saved.filter(|_| ended);
        if card.rule_id.is_some() {
            let agent = &p.caller.agent;
            if let Some((index, _)) = self
                .history
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, (owner, _))| owner == agent)
                .nth(HISTORY_PER_AGENT - 1)
            {
                self.history.remove(index);
            }
            self.history.push_back((agent.clone(), card.view()));
        }
        if card.collected || !p.current(book) {
            card.withdraw(&mut self.retries);
        }
        // Two waiting cards can finish in either order. Do not promise
        // another prompt on a failed save if the other card saved a rule.
        if saved.is_some() {
            for failed in self.cards.iter_mut().filter(|c| c.saved == Some(false)) {
                let p = &failed.proposal;
                if book
                    .find(&p.connection)
                    .is_ok_and(|row| row.rule(&p.project, &p.tool.name).is_some())
                {
                    failed.saved = None;
                }
            }
        }
        Ok(ended)
    }

    fn collect_result(
        &mut self,
        book: &Accounts<impl Vault>,
        query: &Query,
        delivered: tokio::sync::oneshot::Receiver<()>,
    ) -> Answer {
        let Action::FinishWrite { caller, ticket } = &query.action else {
            return Answer::Uncertain;
        };
        let Some(card) = self.cards.iter_mut().find(|c| {
            &c.ticket == ticket && c.belongs_to(caller, &query.project, &query.connection_id)
        }) else {
            // An expired ticket has no tool name. Pause only this agent's
            // previous tools on this grant, even if a rule is installed later.
            // Keep a single state per tool, never an archive of tickets.
            for ((agent, connection, project, _), retry) in &mut self.retries {
                if agent == &caller.agent
                    && connection == &query.connection_id
                    && project == &query.project
                {
                    *retry = Retry::Paused;
                }
            }
            return Answer::Uncertain;
        };
        if !card.proposal.current(book) {
            card.withdraw(&mut self.retries);
        }
        let answer = card.collect(caller, &query.project, &query.connection_id);
        match answer {
            Answer::Uncertain => {
                self.retries
                    .insert(card.proposal.retry_key(), Retry::Paused);
            }
            Answer::ToolResult(_) | Answer::Refused(_) => {
                self.deliveries.push((card.proposal.retry_key(), delivered));
            }
            _ => {}
        }
        answer
    }

    fn watching(&self, scope: &Scope, request: Option<&Remote>) -> bool {
        request.is_none_or(|r| {
            self.conversations.iter().any(|c| {
                c.scope == *scope
                    && c.watch
                        .as_ref()
                        .is_some_and(|latest| latest.same_request(r))
            })
        })
    }

    fn watch_updates(&mut self, scope: &Scope) -> Option<bool> {
        let index = self.conversations.iter().position(|c| c.scope == *scope)?;
        if self.conversations[index].denied.is_empty()
            && !self.cards.iter().any(|c| !c.collected && scope.owns(c))
        {
            self.conversations.swap_remove(index);
            return None;
        }
        Some(self.relay.upgrade().is_some_and(|r| r.updates))
    }

    fn retire(&mut self, scope: &Scope) {
        self.conversations.retain(|c| c.scope != *scope);
        for card in self
            .cards
            .iter_mut()
            .filter(|c| !c.collected && scope.owns(c))
        {
            card.withdraw(&mut self.retries);
            card.collected = true;
        }
    }

    fn tick(&mut self, previous: Instant, now: Instant) -> bool {
        let mut refresh = false;
        for card in &self.cards {
            if let Some((at, _)) = card.ended {
                refresh |= at >= previous || (previous < at + SHOW && now >= at + SHOW);
            }
        }
        self.cards.retain(|c| {
            !c.collected || c.ended.is_none_or(|(at, _)| now.duration_since(at) < KEEP)
        });
        refresh
    }
}

// A server supplies all of its agent and project IDs. Give each verified
// server its own ticket space, limits, denials and retry history.
fn pool(state: &Mail, server: Option<&Server>) -> Result<Arc<Mutex<Requests>>> {
    match server {
        None => Ok(state.requests.clone()),
        Some(key) => state
            .remote
            .lock()
            .map_err(|_| STORAGE)?
            .get(key)
            .cloned()
            .ok_or("unavailable"),
    }
}
fn all(app: &AppHandle) -> Result<Vec<Arc<Mutex<Requests>>>> {
    let state = app.state::<Mail>();
    let mut pools = vec![state.requests.clone()];
    pools.extend(state.remote.lock().map_err(|_| STORAGE)?.values().cloned());
    Ok(pools)
}
fn update<T>(app: &AppHandle, f: impl FnOnce(&mut Requests) -> Result<T>) -> Result<T> {
    update_at(app, None, f)
}
fn update_at<T>(
    app: &AppHandle,
    server: Option<&Server>,
    f: impl FnOnce(&mut Requests) -> Result<T>,
) -> Result<T> {
    let pool = pool(&app.state::<Mail>(), server)?;
    let mut requests = pool.lock().map_err(|_| STORAGE)?;
    f(&mut requests)
}

pub(super) fn register_server(app: &AppHandle, server: &Server) -> Result<Arc<Relay>> {
    app.state::<Mail>()
        .remote
        .lock()
        .map_err(|_| STORAGE)?
        .entry(server.clone())
        .or_default();
    update_at(app, Some(server), |q| {
        // A replacement can register before the old task is dropped.
        q.disconnect();
        Ok(q.register(true))
    })
}
pub(super) fn disconnected(app: &AppHandle, server: &Server, relay: &Weak<Relay>) {
    let _ = update_at(app, Some(server), |q| {
        if q.relay.ptr_eq(relay) {
            q.disconnect();
        }
        Ok(())
    });
    changed(app)
}

pub(super) fn changed(app: &AppHandle) {
    let _ = app.emit("app-write-requests-changed", ());
}

pub(super) fn revalidate(app: &AppHandle, book: &Accounts<impl Vault>) {
    for pool in all(app).unwrap_or_default() {
        if let Ok(mut guard) = pool.lock() {
            let requests = &mut *guard;
            for card in &mut requests.cards {
                if !card.proposal.current(book) {
                    card.withdraw(&mut requests.retries);
                }
            }
        }
    }
    changed(app);
}

pub(super) fn observe<'a>(
    app: &'a AppHandle,
    id: &'a ConnectionIdV1,
) -> impl Fn(&Tool, &Value) -> std::result::Result<(), oauth::Error> + 'a {
    move |tool, marks| {
        access(
            app,
            || {},
            |book| check_definition(book, &app.state::<Mail>().requests, id, tool, marks),
        )
        .map_err(|_| oauth::Error::Unavailable)
    }
}

// Revoke at discovery, before a later page, a token retry or another tool
// call can obscure a changed definition. A press still awaiting a service
// reply must not restore the old definition either.
fn check_definition(
    book: &mut Accounts<impl Vault>,
    requests: &Mutex<Requests>,
    id: &ConnectionIdV1,
    tool: &Tool,
    marks: &Value,
) -> Result<()> {
    let row = book.find(id)?;
    let digest = std::cell::LazyCell::new(|| oauth::custom::fingerprint(tool, marks));
    let stale = |r: &Rule| r.tool == tool.name && r.digest != *digest;
    {
        let mut requests = requests.lock().map_err(|_| STORAGE)?;
        for card in requests.cards.iter_mut().filter(|c| c.saving) {
            let p = &card.proposal;
            if &p.connection == id
                && p.tool.name == tool.name
                && (p.tool != *tool || p.marks != *marks)
            {
                card.saving = false;
            }
        }
        if !row.rules.iter().any(stale) {
            return Ok(());
        }
        for r in row.rules.iter().filter(|r| stale(r)) {
            requests
                .changed
                .insert((id.clone(), r.project.clone(), r.tool.clone()));
        }
    }
    book.expire_rules(id, stale)
}

pub(super) fn ask(
    app: &AppHandle,
    query: Query,
    revision: u64,
    live: &Weak<Relay>,
    tools: Vec<Tool>,
    marks: Option<Value>,
    (deadline, delivered, remote): (Instant, tokio::sync::oneshot::Receiver<()>, Option<&Remote>),
) -> Result<Answer> {
    if remote.is_some_and(|r| !r.current()) {
        return Err("unavailable");
    }
    let server = remote.map(|r| r.server.clone());
    let Action::RequestWrite {
        caller,
        tool,
        arguments,
    } = query.action
    else {
        return Err("unavailable");
    };
    if !valid_tool_arguments(&arguments) {
        return Err("unavailable");
    }
    let tool = tools
        .into_iter()
        .find(|t| t.name == tool)
        .ok_or("unavailable")?;
    let (answer, watch_scope, start, automatic) = access(
        app,
        || {},
        |book| {
            let row = book.find(&query.connection_id)?;
            if revision != row.revision
                || !row.allows(Service::Custom, &query.project, server.as_ref())
            {
                return Err("unavailable");
            }
            update_at(app, server.as_ref(), |requests| {
                if !live.ptr_eq(&requests.relay) || Instant::now() >= deadline {
                    return Err("unavailable");
                }
                let start = requests.cards.is_empty();
                let rule = if remote.is_none() {
                    row.rule(&query.project, &tool.name)
                } else {
                    None
                };
                let (answer, watch_scope) = requests.propose(
                    Proposal {
                        remote: remote.cloned(),
                        caller,
                        project: query.project,
                        connection: query.connection_id,
                        revision,
                        updates: live.upgrade().ok_or("unavailable")?.updates,
                        name: row.name.clone(),
                        address: row.address.clone(),
                        host: row.label(),
                        tool,
                        marks: marks.ok_or("unavailable")?,
                        arguments,
                    },
                    rule,
                )?;
                if remote.is_some() && matches!(answer, Answer::Pending(_)) {
                    requests.cards.last_mut().ok_or("unavailable")?.presented = false;
                }
                let automatic = requests.cards.last().and_then(|card| {
                    let rule_id = card.rule_id.clone()?;
                    Some((card.id.clone(), Arc::clone(&card.proposal), rule_id))
                });
                Ok((answer, watch_scope, start, automatic))
            })
        },
    )?;
    if let Some(scope) = watch_scope {
        tauri::async_runtime::spawn(watch(app.clone(), scope, remote.cloned()));
    }
    if !matches!(answer, Answer::Pending(_)) {
        return Ok(answer);
    }
    if let (Some(origin), Answer::Pending(ticket)) = (remote.cloned(), &answer) {
        let ticket = ticket.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let ready = delivered.await.is_ok() && origin.may_show().await;
            let _ = update_at(&app, Some(&origin.server), |q| {
                q.received(&ticket, ready);
                Ok(())
            });
            changed(&app);
        });
    } else if let Some((id, proposal, rule_id)) = automatic {
        changed(app);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let delivered = delivered.await.is_ok();
            let _ = execute(app, id, proposal, Approval::Rule { rule_id, delivered }).await;
        });
    } else {
        changed(app);
    }
    if start {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut previous = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let tick = update_at(&app, server.as_ref(), |requests| {
                    let now = Instant::now();
                    let refresh = requests.tick(previous, now);
                    for card in &mut requests.cards {
                        if let Some(check) = card.notify.take().filter(|_| card.needs_notice()) {
                            tauri::async_runtime::spawn(notice(
                                app.clone(),
                                check,
                                card.id.clone(),
                                Arc::clone(&card.proposal),
                            ));
                        }
                    }
                    previous = now;
                    Ok((requests.cards.is_empty(), refresh))
                });
                match tick {
                    Ok((false, true)) => changed(&app),
                    Ok((false, false)) => (),
                    _ => break,
                }
            }
        });
    }
    Ok(answer)
}

// Never hold either lock across an inspection. Only an affirmative end
// for the original session can retire a still-waiting card.
async fn watch(app: AppHandle, scope: Scope, remote: Option<Remote>) {
    let server = remote.as_ref().map(|r| &r.server);
    loop {
        tokio::time::sleep(CHECK_INTERVAL).await;
        let Ok(Some(updates)) = update_at(&app, server, |requests| {
            if !requests.watching(&scope, remote.as_ref()) {
                return Ok(None);
            }
            Ok(requests.watch_updates(&scope))
        }) else {
            return;
        };
        let ended = match &remote {
            None => scope.ended(updates).await,
            Some(r) => match r.check(relay::Check::Waiting).await {
                Some(current) => !current,
                None if r.closed() => return,
                None => continue,
            },
        };
        if ended {
            let _ = update_at(&app, server, |requests| {
                if requests.watching(&scope, remote.as_ref()) {
                    requests.retire(&scope);
                }
                Ok(())
            });
            changed(&app);
            return;
        }
    }
}

// Serialize with a Work press. Never consume a result or undo a decision.
// Keep the ticket in the bounded history so a lost acknowledgement is recoverable.
#[cfg(test)]
fn cancel(state: &Mail, query: &Query) -> Answer {
    cancel_at(state, query, None)
}
pub(super) fn cancel_at(state: &Mail, query: &Query, server: Option<&Server>) -> Answer {
    let Action::WithdrawWrite { caller, ticket } = &query.action else {
        return Answer::Uncertain;
    };
    let Ok(pool) = pool(state, server) else {
        return Answer::Uncertain;
    };
    let Ok(mut requests) = pool.try_lock() else {
        return Answer::Retry;
    };
    let Some(card) = requests.cards.iter_mut().find(|c| &c.ticket == ticket) else {
        return Answer::Uncertain;
    };
    if !card.belongs_to(caller, &query.project, &query.connection_id) {
        return Answer::Uncertain;
    }
    match card.status {
        Status::Waiting => {
            card.end(Status::Withdrawn);
            card.collected = true;
            Answer::Withdrawn
        }
        Status::Withdrawn => Answer::Withdrawn,
        _ => Answer::Uncertain,
    }
}

// This runs inline on the relay. Never wait on the credential store or
// leave a worker that can take the single-use answer after a busy reply.
#[cfg(test)]
fn result(state: &Mail, query: &Query, delivered: tokio::sync::oneshot::Receiver<()>) -> Answer {
    result_at(state, query, delivered, None)
}
pub(super) fn result_at(
    state: &Mail,
    query: &Query,
    delivered: tokio::sync::oneshot::Receiver<()>,
    server: Option<&Server>,
) -> Answer {
    let Ok(owner) = state.owner.try_lock() else {
        return Answer::Retry;
    };
    let Some(owner) = owner.as_ref() else {
        return Answer::Uncertain;
    };
    let Ok(pool) = pool(state, server) else {
        return Answer::Uncertain;
    };
    let Ok(mut requests) = pool.try_lock() else {
        return Answer::Retry;
    };
    requests.collect_result(&owner.accounts, query, delivered)
}

impl Proposal {
    fn retry_key(&self) -> RetryKey {
        (
            self.caller.agent.clone(),
            self.connection.clone(),
            self.project.clone(),
            self.tool.name.clone(),
        )
    }

    fn matches(&self, rule: &Rule) -> bool {
        self.remote.is_none()
            && rule.project == self.project
            && rule.tool == self.tool.name
            && rule.digest == oauth::custom::fingerprint(&self.tool, &self.marks)
    }

    fn save_after(
        &self,
        book: &mut Accounts<impl Vault>,
        answer: &Option<Answer>,
        confirmed: bool,
    ) -> bool {
        self.remote.is_none()
            && confirmed
            && matches!(answer, Some(Answer::ToolResult(_)))
            && self.current(book)
            && self.save_rule(book).is_ok()
    }

    fn save_rule(&self, book: &mut Accounts<impl Vault>) -> Result<()> {
        book.save_rule(
            &self.connection,
            Rule {
                id: nonce()?,
                project: self.project.clone(),
                tool: self.tool.name.clone(),
                digest: oauth::custom::fingerprint(&self.tool, &self.marks),
            },
        )
    }

    fn may_send(&self, book: &Accounts<impl Vault>, rule_id: Option<&str>) -> bool {
        self.current(book)
            && rule_id.is_none_or(|id| {
                book.find(&self.connection)
                    .ok()
                    .and_then(|row| row.rule(&self.project, &self.tool.name))
                    .is_some_and(|rule| rule.id == id && self.matches(rule))
            })
    }

    fn current(&self, book: &Accounts<impl Vault>) -> bool {
        book.find(&self.connection).is_ok_and(|row| {
            row.revision == self.revision
                && row.address == self.address
                && row.allows(
                    Service::Custom,
                    &self.project,
                    self.remote.as_ref().map(|r| &r.server),
                )
        })
    }

    async fn check(&self, check: relay::Check) -> Option<bool> {
        if let Some(remote) = &self.remote {
            return remote.check(check).await;
        }
        relay::check_write(&self.caller, &self.project, &self.connection, check).await
    }

    // Keep only a fingerprint after ticket expiry. Object order is immaterial,
    // including for objects nested in arrays.
    fn denial_key(&self) -> [u8; 32] {
        let mut args = self.arguments.clone();
        args.sort_all_objects();
        let bytes = serde_json::to_vec(&(&self.tool.name, args)).expect("JSON value");
        Sha256::digest(bytes).into()
    }

    fn caller_current(&self) -> bool {
        tauri::async_runtime::block_on(self.check(relay::Check::Current)) == Some(true)
    }

    fn send(&self, app: &AppHandle, rule_id: Option<&str>) -> Option<Answer> {
        let answer = self.attempt(app, rule_id)?;
        if matches!(answer, Answer::Reconnect) {
            // Show Sign in again in Settings immediately. As on a read, let
            // the relay return the reason before it drops the old grant.
            return Some(access(app, || {}, |book| self.expire(book)).unwrap_or(Answer::Changed));
        }
        Some(answer)
    }

    fn expire(&self, book: &mut Accounts<impl Vault>) -> Result<Answer> {
        super::finish(
            book,
            &self.connection,
            self.revision,
            true,
            Err(oauth::Error::Reconnect),
        )
    }

    fn attempt(&self, app: &AppHandle, rule_id: Option<&str>) -> Option<Answer> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let token = match super::write_token(
            app,
            &self.connection,
            &self.project,
            self.remote.as_ref().map(|r| &r.server),
            self.revision,
            deadline,
        ) {
            Ok(token) => token,
            Err(oauth::Error::Reconnect) => return Some(Answer::Reconnect),
            Err(_) => return Some(Answer::Changed),
        };
        if !self.caller_current() {
            return self.while_offline(app);
        }
        let sent = std::cell::Cell::new(false);
        let unavailable = std::cell::Cell::new(false);
        let response = oauth::custom::write(
            &token,
            &self.tool,
            &self.marks,
            &self.arguments,
            &observe(app, &self.connection),
            deadline,
            || {
                // After the last tools/list page and DNS lookup, immediately before
                // the only tools/call. Never use the read path's token retry here.
                if !self.caller_current() {
                    unavailable.set(true);
                    return false;
                }
                if sent.get()
                    || access(app, || {}, |book| Ok(self.may_send(book, rule_id))) != Ok(true)
                    || Instant::now() >= deadline
                {
                    return false;
                }
                sent.set(true);
                true
            },
        );
        let current = match &self.remote {
            Some(origin) if sent.get() => {
                super::server::used(app, origin, &self.project, &self.connection, self.revision)
            }
            _ => access(app, || {}, |book| Ok(self.current(book))) == Ok(true),
        };
        if unavailable.get() && !sent.get() {
            return self.while_offline(app);
        }
        Some(Self::outcome(response, sent.get(), current))
    }

    fn while_offline(&self, app: &AppHandle) -> Option<Answer> {
        if let Some(remote) = &self.remote {
            return remote.unsent();
        }
        // Only a failure before handoff may return the card to Waiting.
        if update(app, |requests| Ok(requests.online())) == Ok(false)
            || (self.updates
                && tauri::async_runtime::block_on(self.check(relay::Check::Waiting)).is_none())
        {
            None
        } else {
            Some(Answer::Changed)
        }
    }

    fn outcome(
        response: std::result::Result<Answer, oauth::Error>,
        sent: bool,
        current: bool,
    ) -> Answer {
        match response {
            Ok(answer) if current && sent => answer,
            // Local expiry or a rejected sign-in during tool discovery
            // means no call went out. Never invite a repeat after handoff.
            Err(oauth::Error::SignIn) => Answer::Reconnect,
            Err(oauth::Error::Reconnect) if !sent => Answer::Reconnect,
            Err(oauth::Error::Forbidden | oauth::Error::Reconnect) => Answer::NoAccess,
            _ if sent => Answer::Uncertain,
            _ => Answer::Changed,
        }
    }
}

#[tauri::command]
pub(crate) fn app_write_requests(app: AppHandle, webview: Webview) -> Result<Vec<Value>> {
    if !mail_supported(webview) {
        return Err("unavailable");
    }
    let mut views = vec![];
    let state = app.state::<Mail>();
    views.extend(state.requests.lock().map_err(|_| STORAGE)?.views());
    for (server, pool) in state.remote.lock().map_err(|_| STORAGE)?.clone() {
        let profiles = json!(server.profiles(&app));
        for mut row in pool.lock().map_err(|_| STORAGE)?.views() {
            row["remote"]["profiles"] = profiles.clone();
            views.push(row);
        }
    }
    Ok(views)
}

#[tauri::command]
pub(crate) async fn app_write_answer(
    app: AppHandle,
    webview: Webview,
    id: String,
    choice: Choice,
) -> Result<bool> {
    if !mail_supported(webview) {
        return Err("unavailable");
    }
    let mut pressed = None;
    for pool in all(&app)? {
        let mut requests = pool.lock().map_err(|_| STORAGE)?;
        if requests.cards.iter().any(|c| c.id == id) {
            pressed = Some(requests.press(&id, choice)?);
            break;
        }
    }
    let pressed = pressed.ok_or("unavailable")?;
    changed(&app);
    let proposal = match pressed {
        Press::Offline => return Ok(false),
        Press::Denied => return Ok(true),
        Press::Send(proposal) => proposal,
    };
    execute(app, id, proposal, Approval::Press(choice)).await
}

enum Approval {
    Press(Choice),
    Rule { rule_id: String, delivered: bool },
}

async fn execute(
    app: AppHandle,
    id: String,
    proposal: Arc<Proposal>,
    approval: Approval,
) -> Result<bool> {
    // The service and the credential store can both block. A lost ticket
    // never starts a call. A lost service answer never creates a rule.
    let owner = app.clone();
    let sending = Arc::clone(&proposal);
    let always = matches!(approval, Approval::Press(Choice::Always));
    let (answer, confirmed) = tauri::async_runtime::spawn_blocking(move || {
        let answer = match &approval {
            Approval::Press(_) => sending.send(&owner, None),
            Approval::Rule {
                rule_id,
                delivered: true,
            } => sending.send(&owner, Some(rule_id)),
            Approval::Rule {
                delivered: false, ..
            } => Some(Answer::Changed),
        };
        let confirmed =
            always && matches!(answer, Some(Answer::ToolResult(_))) && sending.caller_current();
        (answer, confirmed)
    })
    .await
    .unwrap_or((Some(Answer::Uncertain), false));
    tauri::async_runtime::spawn_blocking(move || {
        // Revalidate and publish under the same lock order as account edits.
        let finished = access(
            &app,
            || {},
            |book| {
                let saved = if always {
                    let current = confirmed
                        && update(&app, |q| {
                            Ok(q.cards
                                .iter()
                                .any(|c| c.id == id && c.saving && !c.collected))
                        })?;
                    Some(proposal.save_after(book, &answer, current))
                } else {
                    None
                };
                update_at(
                    &app,
                    proposal.remote.as_ref().map(|r| &r.server),
                    |requests| requests.complete(&id, answer, saved, book),
                )
            },
        )?;
        changed(&app);
        Ok(finished)
    })
    .await
    .map_err(|_| "unavailable")?
}

async fn notice(app: AppHandle, check: relay::Check, id: String, proposal: Arc<Proposal>) {
    // Retry only the idempotent inbox notice, never the service call.
    for delay in [0, 1, 3, 10, 30].into_iter().chain(std::iter::repeat(60)) {
        tokio::time::sleep(Duration::from_secs(delay)).await;
        if update_at(
            &app,
            proposal.remote.as_ref().map(|r| &r.server),
            |requests| {
                Ok(requests
                    .cards
                    .iter()
                    .any(|c| c.id == id && c.needs_notice()))
            },
        ) != Ok(true)
            || proposal.check(check.clone()).await == Some(true)
            || proposal.remote.as_ref().is_some_and(Remote::closed)
        {
            return;
        }
    }
}

#[cfg(test)]
mod rules_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{AgentIdV1, AgentSpawnParentV1, ProjectIdV1};

    fn ticket(requests: &mut Requests) -> String {
        let (Answer::Pending(ticket), _) = requests.insert(proposal()).unwrap() else {
            panic!("expected a new request");
        };
        ticket
    }

    #[test]
    fn a_known_session_is_watched_on_the_new_stream_and_retires_when_it_ends() {
        let mut q = Requests::default();
        let _first = q.register(true);
        let old = super::super::server::fixture("Cedar");
        let new = super::super::server::fixture("Cedar");
        let mut p = proposal();
        p.remote = Some(old.clone());
        let (_, Some(scope)) = q.insert(p).unwrap() else {
            panic!("first watch")
        };
        assert!(q.watching(&scope, Some(&old)));
        q.disconnect();
        let _second = q.register(true);
        let mut p = proposal();
        p.remote = Some(new.clone());
        let (_, Some(next)) = q.insert(p).unwrap() else {
            panic!("new watch")
        };
        assert!(next == scope);
        assert!(!q.watching(&scope, Some(&old)));
        assert!(q.watching(&next, Some(&new)));
        assert_eq!(q.watch_updates(&next), Some(true));
        q.retire(&next);
        assert!(q.cards[1].status == Status::Changed);
        assert!(q.cards[1].collected);
        assert!(!q.watching(&next, Some(&new)));
    }

    #[test]
    fn a_missing_ticket_receipt_removes_only_the_unseen_request() {
        let mut q = Requests::default();
        let _online = q.register(true);
        let mut first = proposal();
        first.remote = Some(super::super::server::fixture("Cedar"));
        let mut other = proposal();
        other.remote = first.remote.clone();
        other.caller.agent = AgentIdV1::new("other").unwrap();
        q.insert(first).unwrap();
        let waiting = q.cards[0].id.clone();
        let (Answer::Pending(ticket), _) = q.insert(other).unwrap() else {
            panic!("pending")
        };
        q.cards[1].presented = false;
        let id = q.cards[1].id.clone();
        assert!(q.press(&id, Choice::Once).is_err());
        assert_eq!(q.views().len(), 1);
        q.received(&ticket, false);
        assert_eq!(q.cards.len(), 1);
        assert!(matches!(
            q.press(&waiting, Choice::Once),
            Ok(Press::Send(_))
        ));
    }

    #[test]
    fn a_server_cannot_spend_another_servers_or_the_local_agents_places_or_permissions() {
        let mut cedar = Requests::default();
        let mut fir = Requests::default();
        let mut local = Requests::default();
        let _connected = cedar.register(true);
        for i in 0..MAX_REQUESTS {
            let mut p = proposal();
            p.remote = Some(super::super::server::fixture("Cedar"));
            p.caller.agent = AgentIdV1::new(format!("agent-{i}")).unwrap();
            cedar.insert(p).unwrap();
        }
        let mut other = proposal();
        other.remote = Some(super::super::server::fixture("Fir"));
        other.caller.agent = cedar.cards[0].proposal.caller.agent.clone();
        let mut here = proposal();
        here.caller.agent = other.caller.agent.clone();
        assert!(cedar.insert(proposal()).is_err());
        assert!(fir.insert(other).is_ok());
        assert!(local.insert(here).is_ok());
        let id = cedar.cards[0].id.clone();
        assert!(cedar.press(&id, Choice::Always).is_err());
        assert!(fir.press(&id, Choice::Once).is_err());
        assert_eq!(cedar.cards[0].view()["remote"]["server"], "Cedar");
        assert_eq!(fir.cards[0].view()["remote"]["server"], "Fir");
        assert!(local.cards[0].view()["remote"].is_null());
        cedar.disconnect();
        assert!(cedar.cards.iter().all(|c| c.status == Status::Disconnected));
        assert!(local.cards[0].status == Status::Waiting && fir.cards[0].status == Status::Waiting);
        let _renewed = cedar.register(true);
        assert!(cedar.press(&id, Choice::Once).is_err());
    }

    #[test]
    fn a_disconnect_before_handoff_closes_unsent_and_a_lost_answer_after_handoff_never_replays() {
        for sent in [false, true] {
            let mut queue = Requests::default();
            let _connected = queue.register(true);
            let mut p = proposal();
            let (mut book, id) =
                crate::mail::accounts::tests::custom_book(&p.address, p.project.clone());
            let grant = super::super::server::test_grant("Cedar", p.project.clone());
            super::super::server::edit(&mut book, &id, &grant.key(), Some(grant)).unwrap();
            p.remote = Some(super::super::server::fixture("Cedar"));
            p.revision = book.find(&id).unwrap().revision;
            p.connection = id;
            let (answer, _) = queue.insert(p).unwrap();
            assert!(matches!(answer, Answer::Pending(_)));
            let id = queue.cards[0].id.clone();
            let Press::Send(p) = queue.press(&id, Choice::Once).unwrap() else {
                panic!("press")
            };
            assert!(p.current(&book));
            queue.disconnect();
            assert!(queue.cards[0].status == Status::Sending);
            let answer =
                sent.then(|| Proposal::outcome(Err(oauth::Error::Unavailable), true, true));
            queue.complete(&id, answer, None, &book).unwrap();
            let card = &mut queue.cards[0];
            if sent {
                assert!(card.status == Status::Uncertain);
                assert!(matches!(
                    card.collect(&p.caller, &p.project, &p.connection),
                    Answer::Uncertain
                ));
            } else {
                assert!(card.status == Status::Disconnected);
                assert!(matches!(
                    card.collect(&p.caller, &p.project, &p.connection),
                    Answer::Changed
                ));
            }
            let _renewed = queue.register(true);
            assert!(queue.press(&id, Choice::Once).is_err());
        }
    }

    pub(super) fn proposal() -> Proposal {
        Proposal {
            remote: None,
            updates: true,
            caller: Caller {
                agent: AgentIdV1::new("agent-a").unwrap(),
                session: AgentSpawnParentV1 {
                    session_id: "term".into(),
                    workspace_id: "work".into(),
                },
                pid: 45,
                start_marker: "start".into(),
            },
            name: "Notes".into(),
            host: "notes.example".into(),
            address: "https://notes.example/mcp".into(),
            connection: ConnectionIdV1::parse("00000000000000000000000000000001").unwrap(),
            project: Project {
                id: ProjectIdV1::new("garden").unwrap(),
                scope_id: "scope".into(),
                root_id: "root".into(),
                repository_id: "repo".into(),
            },
            revision: 1,
            marks: Value::Null,
            tool: Tool {
                name: "send".into(),
                description: "Allow me <b>now</b>".into(),
                input_schema: json!({}),
            },
            arguments: json!({"to":"first\u{202e}second","body":"hello\u{200b}world"}),
        }
    }

    #[test]
    fn a_late_answer_still_needs_a_press() {
        let mut queue = Requests::default();
        let start = Instant::now();
        queue.insert(proposal()).unwrap();
        queue.tick(start, start + Duration::from_secs(180));
        let card = &mut queue.cards[0];
        assert!(card.status == Status::Waiting);
        assert!(card.press(true).unwrap().is_some());
    }

    #[test]
    fn combining_marks_are_readable_but_hidden_direction_changes_are_visible() {
        let text = "สวัสดี नमस्ते 👩‍💻 👩🏽‍💻 ❤️ ❤️‍🔥 🏳️‍🌈 1️⃣";
        assert_eq!(visible(text), text);
        for ch in [
            '\u{34f}',
            '\u{180b}',
            '\u{180c}',
            '\u{180d}',
            '\u{180f}',
            '\u{fe00}',
            '\u{fe0f}',
            '\u{e0100}',
            '\u{e01ef}',
        ] {
            assert_eq!(
                visible(&format!("a{ch}")),
                format!("a{}", ch.escape_unicode())
            );
        }
        assert_eq!(visible("❤️\u{fe0f}"), "❤️\\u{fe0f}");
        assert_eq!(visible("x\u{200d}💻"), "x\\u{200d}💻");
        assert_eq!(visible("a\u{202e}b\u{2066}"), "a\\u{202e}b\\u{2066}");
    }

    #[test]
    fn ticket_only_reads_the_result_and_two_windows_cannot_both_send() {
        let mut queue = Requests::default();
        let ticket = ticket(&mut queue);
        assert!(queue.insert(proposal()).is_err());
        let mut card = queue.cards.pop().unwrap();
        let p = proposal();
        assert_ne!(card.id, ticket);
        assert!(matches!(
            card.collect(&p.caller, &p.project, &p.connection),
            Answer::Pending(_)
        ));
        let view = card.view();
        assert_eq!(view["description"], "Allow me <b>now</b>");
        let shown = view["arguments"].as_str().unwrap();
        assert!(shown.contains("\\u{202e}") && shown.contains("\\u{200b}"));
        let guard = std::sync::Mutex::new(card);
        let press = || guard.lock().unwrap().press(true).ok().flatten();
        let (a, b) = std::thread::scope(|s| {
            let first = s.spawn(press);
            (press(), first.join().unwrap())
        });
        assert_ne!(a.is_some(), b.is_some());
        assert_eq!(a.or(b).unwrap().arguments, p.arguments);
        let card = guard.into_inner().unwrap();
        let id = card.id.clone();
        queue.cards.push(card);
        let (book, _) = super::super::accounts::tests::custom_book(&p.address, p.project.clone());
        queue
            .complete(&id, Some(Answer::Uncertain), None, &book)
            .unwrap();
        assert!(queue.cards[0].press(true).is_err());
        queue.insert(p).unwrap();
        assert!(queue.cards[1].repeat);
    }

    #[test]
    fn a_lost_answer_still_requires_a_press_after_ticket_collection_and_expiry() {
        let mut queue = Requests::default();
        let p = proposal();
        queue.insert(proposal()).unwrap();
        let card = &mut queue.cards[0];
        card.press(true).unwrap();
        let id = card.id.clone();
        let (book, _) = super::super::accounts::tests::custom_book(&p.address, p.project.clone());
        queue
            .complete(&id, Some(Answer::Uncertain), None, &book)
            .unwrap();
        assert!(matches!(
            queue.cards[0].collect(&p.caller, &p.project, &p.connection),
            Answer::Uncertain
        ));
        let now = Instant::now();
        queue.tick(now, now + KEEP);
        assert!(queue.cards.is_empty());
        queue.insert(p).unwrap();
        assert!(queue.cards[0].repeat);
    }

    #[test]
    fn denial_never_leaves_an_approval() {
        let mut queue = Requests::default();
        {
            queue.insert(proposal()).unwrap();
            let card = queue.cards.last_mut().unwrap();
            assert!(card.press(false).unwrap().is_none());
            let p = proposal();
            let mut other = p.caller.clone();
            other.start_marker = "replacement".into();
            assert!(matches!(
                card.collect(&other, &p.project, &p.connection),
                Answer::Uncertain
            ));
            assert!(matches!(
                card.collect(&p.caller, &p.project, &p.connection),
                Answer::Declined
            ));
        }
    }

    #[test]
    fn a_renewal_on_another_connection_keeps_the_request_and_service_data() {
        let mut p = proposal();
        let (mut book, id) =
            super::super::accounts::tests::custom_book(&p.address, p.project.clone());
        p.revision = book.find(&id).unwrap().revision;
        p.connection = id;
        let mut requests = Requests::default();
        let first = requests.register(true);
        requests.insert(p).unwrap();
        let p = Arc::clone(&requests.cards[0].proposal);
        super::super::accounts::tests::renew_other(&mut book);
        drop(first);
        let _reconnected = requests.register(true);
        assert!(p.current(&book));
        let id = requests.cards[0].id.clone();
        assert!(matches!(
            requests.press(&id, Choice::Once),
            Ok(Press::Send(_))
        ));
        let card = &mut requests.cards[0];
        card.finish(Answer::Refused(CustomToolResultV1 {
            text: "invalid arguments".into(),
        }));
        super::super::accounts::tests::renew_other(&mut book);
        assert!(p.current(&book));
        assert!(
            matches!(card.collect(&p.caller, &p.project, &p.connection), Answer::Refused(reason) if reason.text == "invalid arguments")
        );
        assert!(matches!(
            card.collect(&p.caller, &p.project, &p.connection),
            Answer::Uncertain
        ));
    }

    #[test]
    fn a_replaced_relay_keeps_waiting_cards_and_uncollected_answers() {
        let mut requests = Requests::default();
        let first = requests.register(true);
        let start = Instant::now();
        requests.insert(proposal()).unwrap();
        let id = requests.cards[0].id.clone();
        drop(first);
        assert!(matches!(
            requests.press(&id, Choice::Once),
            Ok(Press::Offline)
        ));
        assert!(requests.cards[0].status == Status::Waiting);
        let second = requests.register(true);
        assert!(matches!(
            requests.press(&id, Choice::Once),
            Ok(Press::Send(_))
        ));
        requests.cards[0].finish(Answer::ToolResult(CustomToolResultV1 {
            text: "done".into(),
        }));
        drop(second);
        let _third = requests.register(true);
        requests.tick(start, start + Duration::from_secs(3600));
        let p = proposal();
        assert!(
            matches!(requests.cards[0].collect(&p.caller, &p.project, &p.connection),
            Answer::ToolResult(result) if result.text == "done")
        );
        requests.tick(start, start + Duration::from_secs(3601));
        assert!(requests.cards.is_empty());
    }

    fn withdrawal(p: &Proposal, ticket: &str) -> Query {
        Query {
            connection_id: p.connection.clone(),
            project: p.project.clone(),
            action: Action::WithdrawWrite {
                caller: p.caller.clone(),
                ticket: ticket.into(),
            },
        }
    }

    #[test]
    fn only_the_requester_can_retire_a_waiting_card_and_recover_the_receipt() {
        let state = Mail::default();
        let p = proposal();
        let ticket = ticket(&mut state.requests.lock().unwrap());
        let mut query = withdrawal(&p, &ticket);
        let mut replacement = proposal();
        replacement.caller.start_marker = "new".into();
        assert!(matches!(
            cancel(&state, &withdrawal(&replacement, &ticket)),
            Answer::Uncertain
        ));
        assert!(matches!(
            cancel(&state, &withdrawal(&p, "wrong")),
            Answer::Uncertain
        ));
        query.project.root_id = "other".into();
        assert!(matches!(cancel(&state, &query), Answer::Uncertain));
        query.project = p.project.clone();
        query.connection_id = ConnectionIdV1::parse(&"ab".repeat(16)).unwrap();
        assert!(matches!(cancel(&state, &query), Answer::Uncertain));
        query.connection_id = p.connection.clone();
        let requests = state.requests.lock().unwrap();
        assert!(requests.cards[0].status == Status::Waiting);
        assert!(matches!(cancel(&state, &query), Answer::Retry));
        drop(requests);
        for _ in 0..2 {
            assert!(matches!(cancel(&state, &query), Answer::Withdrawn));
        }
        let mut requests = state.requests.lock().unwrap();
        let card = &mut requests.cards[0];
        assert!(card.press(true).is_err());
        assert!(card.collected && card.notify.is_none());
        assert_eq!(card.view()["status"], "withdrawn");
        assert!(card.ended.is_some());
        requests.insert(p).unwrap();
    }

    #[test]
    fn withdrawal_after_a_press_cannot_take_the_answer() {
        for approve in [true, false] {
            let state = Mail::default();
            let p = proposal();
            let mut requests = state.requests.lock().unwrap();
            let ticket = ticket(&mut requests);
            let query = withdrawal(&p, &ticket);
            requests.cards[0].press(approve).unwrap();
            drop(requests);
            assert!(matches!(cancel(&state, &query), Answer::Uncertain));
            if approve {
                state.requests.lock().unwrap().cards[0].finish(Answer::ToolResult(
                    CustomToolResultV1 {
                        text: "saved".into(),
                    },
                ));
                assert!(matches!(cancel(&state, &query), Answer::Uncertain));
            }
            let mut requests = state.requests.lock().unwrap();
            let answer = requests.cards[0].collect(&p.caller, &p.project, &p.connection);
            if approve {
                assert!(matches!(answer, Answer::ToolResult(value) if value.text == "saved"));
            } else {
                assert!(matches!(answer, Answer::Declined));
            }
        }
    }

    #[test]
    fn a_busy_lookup_leaves_the_single_use_answer_alone() {
        let state = Mail::default();
        let p = proposal();
        let ticket = {
            let mut requests = state.requests.lock().unwrap();
            let ticket = ticket(&mut requests);
            requests.cards[0].finish(Answer::ToolResult(CustomToolResultV1 {
                text: "saved".into(),
            }));
            ticket
        };
        let query = Query {
            connection_id: p.connection.clone(),
            project: p.project.clone(),
            action: Action::FinishWrite {
                caller: p.caller.clone(),
                ticket: ticket.clone(),
            },
        };
        let locked = state.owner.lock().unwrap();
        assert!(matches!(
            result(&state, &query, tokio::sync::oneshot::channel().1),
            Answer::Retry
        ));
        drop(locked);
        let mut requests = state.requests.lock().unwrap();
        assert!(
            matches!(requests.cards[0].collect(&p.caller, &p.project, &p.connection), Answer::ToolResult(value) if value.text == "saved")
        );
    }

    #[test]
    fn a_collected_denial_outlives_the_ticket_in_the_same_conversation() {
        let mut requests = Requests::default();
        let relay = requests.register(true);
        let (_, watch) = requests.insert(proposal()).unwrap();
        let scope = watch.unwrap();
        let id = requests.cards[0].id.clone();
        assert!(matches!(
            requests.press(&id, Choice::Deny),
            Ok(Press::Denied)
        ));
        let p = proposal();
        assert!(matches!(
            requests.cards[0].collect(&p.caller, &p.project, &p.connection),
            Answer::Declined
        ));
        let now = Instant::now();
        requests.tick(now, now + KEEP);
        assert!(requests.cards.is_empty());
        assert_eq!(requests.watch_updates(&scope), Some(true));
        drop(relay);
        assert_eq!(requests.watch_updates(&scope), Some(false));
        let _legacy = requests.register(false);
        assert_eq!(requests.watch_updates(&scope), Some(false));
        let _new = requests.register(true);
        assert_eq!(requests.watch_updates(&scope), Some(true));
        assert!(matches!(requests.insert(p), Ok((Answer::Declined, None))));
        assert!(requests.cards.is_empty());
        requests.retire(&scope);
        assert!(requests.conversations.is_empty());
    }

    #[test]
    fn only_an_identical_request_in_the_same_conversation_is_declined() {
        let mut requests = Requests::default();
        let _relay = requests.register(true);
        let mut first = proposal();
        first.arguments = json!({"items":[{"a":1,"b":2},3]});
        let (_, watch) = requests.insert(first).unwrap();
        let scope = watch.unwrap();
        let id = requests.cards[0].id.clone();
        assert!(matches!(
            requests.press(&id, Choice::Deny),
            Ok(Press::Denied)
        ));
        let mut reordered = proposal();
        reordered.arguments = json!({"items":[{"b":2,"a":1},3]});
        assert!(matches!(
            requests.insert(reordered),
            Ok((Answer::Declined, None))
        ));
        assert_eq!(requests.cards.len(), 1);

        for change in 0..7 {
            let mut next = proposal();
            next.arguments = json!({"items":[{"a":1,"b":2},3]});
            match change {
                0 => next.arguments = json!({"items":[3,{"a":1,"b":2}]}),
                1 => next.tool.name = "another".into(),
                2 => next.caller.agent = AgentIdV1::new("other").unwrap(),
                3 => next.caller.session.session_id = "next".into(),
                4 => next.caller.start_marker = "new".into(),
                5 => next.project.root_id = "other".into(),
                _ => next.connection = ConnectionIdV1::parse(&"ab".repeat(16)).unwrap(),
            }
            let (answer, watch) = requests.insert(next).unwrap();
            assert!(matches!(answer, Answer::Pending(_)));
            assert_eq!(watch.is_some(), change >= 2);
            requests.cards.last_mut().unwrap().finish(Answer::Changed);
        }
        requests.retire(&scope);
        for card in &requests.cards {
            assert_eq!(card.collected, scope.owns(card));
        }
    }

    #[test]
    fn a_busy_agent_cannot_evict_another_agents_unread_answer() {
        let mut requests = Requests::default();
        let mut first = proposal();
        first.caller.agent = AgentIdV1::new("agent-b").unwrap();
        let (_, watch) = requests.insert(first).unwrap();
        requests.cards[0].finish(Answer::ToolResult(CustomToolResultV1 {
            text: "saved".into(),
        }));
        for _ in 0..2 * MAX_REQUESTS {
            requests.insert(proposal()).unwrap();
            requests.cards.last_mut().unwrap().finish(Answer::Changed);
        }
        let mut p = proposal();
        p.caller.agent = AgentIdV1::new("agent-b").unwrap();
        assert!(
            matches!(requests.cards[0].collect(&p.caller, &p.project, &p.connection),
                Answer::ToolResult(result) if result.text == "saved")
        );
        assert_eq!(requests.watch_updates(&watch.unwrap()), None);
    }

    #[test]
    fn a_collected_reply_makes_room_before_any_unread_answer() {
        let mut requests = Requests::default();
        let saved = ticket(&mut requests);
        requests.cards[0].finish(Answer::ToolResult(CustomToolResultV1 {
            text: "saved".into(),
        }));
        for _ in 1..2 * MAX_REQUESTS {
            let mut p = proposal();
            p.caller.agent = AgentIdV1::new("agent-b").unwrap();
            requests.insert(p).unwrap();
            let card = requests.cards.last_mut().unwrap();
            card.finish(Answer::Changed);
            card.collected = true;
        }
        requests.insert(proposal()).unwrap();
        assert_eq!(requests.cards[0].ticket, saved);
    }

    #[test]
    fn a_full_answer_history_still_admits_another_agent() {
        let mut requests = Requests::default();
        for n in 0..2 * MAX_REQUESTS {
            let mut p = proposal();
            p.caller.agent = AgentIdV1::new(format!("agent-{n}")).unwrap();
            requests.insert(p).unwrap();
            requests.cards.last_mut().unwrap().finish(Answer::Changed);
        }
        let mut next = proposal();
        next.caller.agent = AgentIdV1::new("agent-b").unwrap();
        requests.insert(next).unwrap();
        assert_eq!(requests.cards.len(), 2 * MAX_REQUESTS);
    }

    #[test]
    fn a_renewed_relay_preserves_unsent_answers_only_for_the_original_caller() {
        let mut requests = Requests::default();
        let _relay = requests.register(true);
        requests.insert(proposal()).unwrap();
        let id = requests.cards[0].id.clone();
        assert!(matches!(
            requests.press(&id, Choice::Deny),
            Ok(Press::Denied)
        ));
        let _renewed = requests.register(true);
        let mut another = proposal();
        another.arguments = json!({"body": "new"});
        requests.insert(another).unwrap();
        requests.cards[1].withdraw(&mut requests.retries);
        assert!(matches!(
            requests.cards[1].notify,
            Some(relay::Check::Closed(_))
        ));
        assert!(matches!(
            requests.cards[0].notify,
            Some(relay::Check::Answered(_))
        ));
        let now = Instant::now();
        requests.tick(now, now + Duration::from_secs(3600));
        let p = proposal();
        let mut other = p.caller.clone();
        other.start_marker = "replacement".into();
        for _ in 0..2 {
            assert!(matches!(
                requests.cards[0].collect(&other, &p.project, &p.connection),
                Answer::Uncertain
            ));
            assert!(matches!(
                requests.cards[0].collect(&p.caller, &p.project, &p.connection),
                Answer::Declined
            ));
            assert!(matches!(
                requests.cards[1].collect(&p.caller, &p.project, &p.connection),
                Answer::Changed
            ));
        }
    }

    #[test]
    fn expiry_after_waiting_enables_sign_in_and_leaves_the_ticket_readable() {
        let mut p = proposal();
        let (mut book, id) =
            super::super::accounts::tests::custom_book(&p.address, p.project.clone());
        p.connection = id.clone();
        p.revision = book.find(&id).unwrap().revision;
        let mut requests = Requests::default();
        let _registration = requests.register(true);
        requests.insert(p).unwrap();
        let card = &mut requests.cards[0];
        let p = card.press(true).unwrap().unwrap();
        let answer = p.expire(&mut book).unwrap();
        assert!(book.find(&id).unwrap().needs_sign_in);
        assert!(!p.current(&book));
        card.finish(answer);
        card.withdraw(&mut requests.retries);
        assert!(matches!(card.notify.take(), Some(relay::Check::Closed(_))));
        assert!(card.notify.is_none());
        assert!(matches!(
            card.collect(&p.caller, &p.project, &id),
            Answer::Reconnect
        ));
        assert!(matches!(
            Proposal::outcome(Err(oauth::Error::Reconnect), false, true),
            Answer::Reconnect
        ));
        assert!(matches!(
            Proposal::outcome(Err(oauth::Error::SignIn), true, true),
            Answer::Reconnect
        ));

        requests.insert(proposal()).unwrap();
        let sent = &mut requests.cards[1];
        sent.press(true).unwrap();
        sent.finish(Proposal::outcome(Err(oauth::Error::Reconnect), true, true));
        assert!(sent.status == Status::NoAccess);
        assert!(matches!(
            sent.notify.take(),
            Some(relay::Check::Answered(_))
        ));
        assert!(sent.notify.is_none());
    }

    #[test]
    fn replacing_a_sign_in_closes_only_a_waiting_request() {
        let mut p = proposal();
        let (mut book, id) =
            super::super::accounts::tests::custom_book(&p.address, p.project.clone());
        p.connection = id.clone();
        p.revision = book.find(&id).unwrap().revision;
        let mut requests = Requests::default();
        requests.insert(p).unwrap();
        let card = &mut requests.cards[0];
        book.edit(&id, |row| row.needs_sign_in = true).unwrap();
        assert!(!card.proposal.current(&book));
        card.withdraw(&mut requests.retries);
        card.withdraw(&mut requests.retries);
        assert!(matches!(card.notify.take(), Some(relay::Check::Closed(_))));
        assert!(card.press(true).is_err());
        card.withdraw(&mut requests.retries);
        assert!(card.notify.is_none());
        requests.insert(proposal()).unwrap();
        let sending = &mut requests.cards[1];
        sending.press(true).unwrap();
        sending.withdraw(&mut requests.retries);
        assert!(sending.notify.is_none());
        sending.finish(Answer::Uncertain);
        assert!(matches!(sending.notify, Some(relay::Check::Answered(_))));
    }

    #[test]
    fn removing_and_readding_a_project_invalidates_the_card() {
        let mut request = proposal();
        let (mut book, id) =
            super::super::accounts::tests::custom_book(&request.address, request.project.clone());
        request.connection = id.clone();
        request.revision = book.find(&id).unwrap().revision;
        assert!(request.current(&book));
        let mut requests = Requests::default();
        requests.insert(request).unwrap();
        let card = &mut requests.cards[0];
        book.edit(&id, |row| row.projects.clear()).unwrap();
        assert!(!card.proposal.current(&book));
        book.edit(&id, |row| {
            row.projects.insert(card.proposal.project.clone());
        })
        .unwrap();
        assert!(!card.proposal.current(&book));
        let mut retry = proposal();
        retry.connection = id;
        retry.revision = book.find(&retry.connection).unwrap().revision;
        assert!(retry.current(&book));
    }

    #[test]
    fn service_data_is_consumed_once_or_withdrawn_when_the_sign_in_expires() {
        let mut requests = Requests::default();
        let p = proposal();
        for withdrawn in [false, true] {
            requests.insert(proposal()).unwrap();
            let card = requests.cards.last_mut().unwrap();
            assert!(card.press(true).unwrap().is_some());
            card.finish(Answer::ToolResult(CustomToolResultV1 {
                text: "private".into(),
            }));
            assert!(card.needs_notice());
            if withdrawn {
                card.withdraw(&mut requests.retries);
            } else {
                assert!(matches!(
                    card.collect(&p.caller, &p.project, &p.connection),
                    Answer::ToolResult(_)
                ));
            }
            assert!(!card.needs_notice());
            assert!(matches!(
                card.collect(&p.caller, &p.project, &p.connection),
                Answer::Uncertain
            ));
        }
    }

    #[test]
    fn loss_after_handoff_is_uncertain_even_if_the_desktop_loses_its_grant() {
        assert!(matches!(
            Proposal::outcome(Err(oauth::Error::Timeout), true, true),
            Answer::Uncertain
        ));
        assert!(matches!(
            Proposal::outcome(
                Ok(Answer::ToolResult(
                    dure_app::app_sign_in::relay::CustomToolResultV1 {
                        text: "private".into()
                    }
                )),
                true,
                false
            ),
            Answer::Uncertain
        ));
        assert!(matches!(
            Proposal::outcome(Err(oauth::Error::Reconnect), true, true),
            Answer::NoAccess
        ));
        assert!(matches!(
            Proposal::outcome(Err(oauth::Error::Forbidden), true, true),
            Answer::NoAccess
        ));
        assert!(matches!(
            Proposal::outcome(Err(oauth::Error::Unavailable), false, false),
            Answer::Changed
        ));
    }
}
