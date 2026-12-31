//! Work owns the press. The relay can propose a call or collect its result,
//! never approve it. No approval survives the press or goes to storage.
use super::{
    access, mail_supported, oauth, relay, Action, Answer, ConnectionIdV1, Mail, Query, Result,
    Service, STORAGE,
};
use dure_app::app_sign_in::relay::{
    valid_tool_arguments, CustomToolResultV1, CustomToolV1 as Tool, ProjectV1 as Project,
    WriteCallerV1 as Caller,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::{Arc, LazyLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, Webview};

const CHECK_INTERVAL: Duration = Duration::from_secs(10);
const SHOW: Duration = Duration::from_secs(12);
const KEEP: Duration = Duration::from_secs(300);
const MAX_REQUESTS: usize = 32;

pub(super) struct Relay {
    updates: bool,
}

pub(super) struct Registration<'a> {
    app: &'a AppHandle,
    pub live: Arc<Relay>,
}

impl<'a> Registration<'a> {
    pub fn new(app: &'a AppHandle, updates: bool) -> Self {
        Self {
            app,
            live: Arc::new(Relay { updates }),
        }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.live = Arc::new(Relay { updates: false });
        withdraw(self.app);
    }
}

struct Proposal {
    caller: Caller,
    project: Project,
    connection: ConnectionIdV1,
    revision: u64,
    live: Weak<Relay>,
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
    Reconnect,
    Refused,
    Changed,
    NoAccess,
    Uncertain,
}

struct Card {
    id: String,
    ticket: String,
    proposal: Arc<Proposal>,
    asked_ms: u64,
    repeat: bool,
    status: Status,
    ended: Option<(Instant, u64)>,
    result: Option<CustomToolResultV1>,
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
fn visible(text: &str) -> String {
    static MARK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\p{M}").expect("Unicode mark"));
    let mut shown = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if matches!(ch, '"' | '\'' | '\\' | '\n')
            || (!ch.is_ascii() && MARK.is_match(ch.encode_utf8(&mut [0; 4])))
            || (ch == '\u{200d}'
                && chars.peek().is_some_and(
                    |c| matches!(*c, '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}'),
                ))
        {
            shown.push(ch);
        } else {
            shown.extend(ch.escape_debug());
        }
    }
    shown
}

impl Card {
    fn view(&self) -> Value {
        let p = &self.proposal;
        json!({
            "id":self.id, "agentId":p.caller.agent, "projectId":p.project.id,
            "sessionId":p.caller.session.session_id,"workspaceId":p.caller.session.workspace_id,
            "host":p.host, "address":p.address, "name":visible(&p.name),
            "tool":p.tool.name, "description":visible(&p.tool.description),
            "arguments":visible(&serde_json::to_string_pretty(&p.arguments).expect("JSON value")),
            "askedMs":self.asked_ms, "answeredMs":self.ended.map(|(_,ms)|ms),
            "status":self.status, "repeat":self.repeat,
        })
    }

    fn end(&mut self, status: Status) {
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

    fn withdraw(&mut self) {
        if self.status == Status::Waiting {
            self.end(Status::Changed);
        }
        // Service text belongs only to the grant that produced it.
        self.result = None;
    }

    fn press(&mut self, approve: bool) -> Result<Option<Arc<Proposal>>> {
        if self.status != Status::Waiting {
            return Err("unavailable");
        }
        if self.proposal.live.strong_count() == 0 {
            self.end(Status::Changed);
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
        !matches!(self.status, Status::Allowed | Status::Refused) || self.result.is_some()
    }

    fn collect(
        &mut self,
        caller: &Caller,
        project: &Project,
        connection: &ConnectionIdV1,
    ) -> Answer {
        let p = &self.proposal;
        if &p.caller != caller || &p.project != project || &p.connection != connection {
            return Answer::Uncertain;
        }
        // The decision survives a relay renewal. Only the service's data is
        // single-use and tied to the original grant.
        match self.status {
            Status::Denied => Answer::Declined,
            Status::Changed => Answer::Changed,
            Status::Reconnect => Answer::Reconnect,
            Status::NoAccess => Answer::NoAccess,
            _ if self.proposal.live.strong_count() == 0 => Answer::Uncertain,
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

#[derive(Default)]
pub(super) struct Requests(Vec<Card>);

impl Requests {
    fn insert(&mut self, proposal: Proposal) -> Result<String> {
        let same_agent = |c: &&Card| c.proposal.caller.agent == proposal.caller.agent;
        if self.0.len() >= MAX_REQUESTS
            || self.0.iter().filter(same_agent).any(|c| c.ended.is_none())
        {
            return Err("unavailable");
        }
        let repeat = self.0.iter().filter(same_agent).any(|c| {
            c.status == Status::Uncertain
                && c.proposal.connection == proposal.connection
                && c.proposal.tool.name == proposal.tool.name
        });
        let ticket = nonce()?;
        self.0.push(Card {
            id: nonce()?,
            ticket: ticket.clone(),
            proposal: Arc::new(proposal),
            asked_ms: now_ms(),
            repeat,
            status: Status::Waiting,
            ended: None,
            result: None,
        });
        Ok(ticket)
    }

    fn tick(&mut self, previous: Instant, now: Instant) -> bool {
        let mut refresh = false;
        for card in &self.0 {
            if let Some((at, _)) = card.ended {
                refresh |= at >= previous || (previous < at + SHOW && now >= at + SHOW);
            }
        }
        self.0
            .retain(|c| c.ended.is_none_or(|(at, _)| now.duration_since(at) < KEEP));
        refresh
    }
}

fn update<T>(app: &AppHandle, f: impl FnOnce(&mut Requests) -> Result<T>) -> Result<T> {
    let state = app.state::<Mail>();
    let mut requests = state.requests.lock().map_err(|_| STORAGE)?;
    f(&mut requests)
}

fn changed(app: &AppHandle) {
    let _ = app.emit("app-write-requests-changed", ());
}

pub(super) fn revalidate(app: &AppHandle, book: &super::Accounts<impl super::accounts::Vault>) {
    invalidate(app, |p| !p.current(book));
}

fn withdraw(app: &AppHandle) {
    invalidate(app, |_| true);
}

fn invalidate(app: &AppHandle, stale: impl Fn(&Proposal) -> bool) {
    let _ = update(app, |requests| {
        for card in &mut requests.0 {
            if stale(&card.proposal) {
                card.withdraw();
            }
        }
        Ok(())
    });
    changed(app);
}

pub(super) fn ask(
    app: &AppHandle,
    query: Query,
    revision: u64,
    live: &Weak<Relay>,
    tools: Vec<Tool>,
    marks: Option<Value>,
    deadline: Instant,
) -> Result<Answer> {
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
    let (ticket, start) = access(
        app,
        || {},
        |book| {
            let row = book.find(&query.connection_id)?;
            if revision != row.revision || !row.permits(Service::Custom, &query.project) {
                return Err("unavailable");
            }
            update(app, |requests| {
                if live.strong_count() == 0 || Instant::now() >= deadline {
                    return Err("unavailable");
                }
                let start = requests.0.is_empty();
                let ticket = requests.insert(Proposal {
                    caller,
                    project: query.project,
                    connection: query.connection_id,
                    revision,
                    live: live.clone(),
                    name: row.name.clone(),
                    address: row.address.clone(),
                    host: row.label(),
                    tool,
                    marks: marks.ok_or("unavailable")?,
                    arguments,
                })?;
                Ok((ticket, start))
            })
        },
    )?;
    changed(app);
    tauri::async_runtime::spawn(watch(app.clone(), ticket.clone()));
    if start {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut previous = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let tick = update(&app, |requests| {
                    let now = Instant::now();
                    let refresh = requests.tick(previous, now);
                    previous = now;
                    Ok((requests.0.is_empty(), refresh))
                });
                match tick {
                    Ok((false, true)) => changed(&app),
                    Ok((false, false)) => (),
                    _ => break,
                }
            }
        });
    }
    Ok(Answer::Pending(ticket))
}

// Never hold either lock across an inspection. Only an affirmative end
// for the original session can retire a still-waiting card.
async fn watch(app: AppHandle, ticket: String) {
    loop {
        tokio::time::sleep(CHECK_INTERVAL).await;
        let Ok(proposal) = update(&app, |requests| {
            requests
                .0
                .iter()
                .find(|c| c.ticket == ticket && c.status == Status::Waiting)
                .map(|c| Arc::clone(&c.proposal))
                .ok_or("unavailable")
        }) else {
            return;
        };
        if proposal.ended().await {
            let _ = update(&app, |requests| {
                if let Some(card) = requests
                    .0
                    .iter_mut()
                    .find(|c| c.ticket == ticket && c.status == Status::Waiting)
                {
                    card.withdraw();
                }
                Ok(())
            });
            changed(&app);
            return;
        }
    }
}

pub(super) fn result(app: &AppHandle, query: &Query, caller: &Caller, ticket: &str) -> Answer {
    access(
        app,
        || {},
        |book| {
            update(app, |requests| {
                let card = requests
                    .0
                    .iter_mut()
                    .find(|c| c.ticket == ticket)
                    .ok_or("unavailable")?;
                if !card.proposal.current(book) {
                    card.withdraw();
                }
                Ok(card.collect(caller, &query.project, &query.connection_id))
            })
        },
    )
    .unwrap_or(Answer::Uncertain)
}

impl Proposal {
    fn current<S: super::accounts::Vault>(&self, book: &super::Accounts<S>) -> bool {
        self.live.strong_count() > 0
            && book.find(&self.connection).is_ok_and(|row| {
                row.revision == self.revision
                    && row.address == self.address
                    && row.permits(Service::Custom, &self.project)
            })
    }

    async fn check(&self, check: relay::Check) -> Option<bool> {
        relay::check_write(&self.caller, &self.project, &self.connection, check).await
    }

    async fn ended(&self) -> bool {
        // The local Host may be gone before the backend can read its exit.
        let root = hmux_client::ProcessDescriptor {
            process_id: self.caller.pid,
            start_marker: self.caller.start_marker.clone(),
        };
        matches!(
            hmux_client::probe_local_process_generation(&root),
            Ok(hmux_client::LocalProcessGenerationStatus::Absent)
        ) || (self.live.upgrade().is_some_and(|relay| relay.updates)
            && self.check(relay::Check::Waiting).await == Some(false))
    }

    fn caller_current(&self) -> bool {
        tauri::async_runtime::block_on(self.check(relay::Check::Current)) == Some(true)
    }

    fn send(&self, app: &AppHandle) -> Answer {
        let token = access(app, relay::changed, |book| {
            if !self.current(book) {
                return Err("unavailable");
            }
            book.token(&self.connection)
        });
        let Ok(token) = token else {
            return Answer::Changed;
        };
        if !self.caller_current() {
            return Answer::Changed;
        }
        let sent = std::cell::Cell::new(false);
        let deadline = Instant::now() + Duration::from_secs(20);
        let response = oauth::custom::write(
            &token,
            &self.tool,
            &self.marks,
            &self.arguments,
            deadline,
            || {
                // After the last tools/list page and DNS lookup, immediately before
                // the only tools/call. Never use the read path's token retry here.
                if sent.get()
                    || !self.caller_current()
                    || access(app, || {}, |book| Ok(self.current(book))) != Ok(true)
                    || Instant::now() >= deadline
                {
                    return false;
                }
                sent.set(true);
                true
            },
        );
        Self::outcome(
            response,
            sent.get(),
            access(app, || {}, |book| Ok(self.current(book))) == Ok(true),
        )
    }

    fn outcome(
        response: std::result::Result<Answer, oauth::Error>,
        sent: bool,
        current: bool,
    ) -> Answer {
        match response {
            Ok(answer) if current && sent => answer,
            Err(oauth::Error::Forbidden) => Answer::NoAccess,
            Err(oauth::Error::Reconnect) => Answer::Reconnect,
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
    update(&app, |requests| {
        Ok(requests
            .0
            .iter()
            .filter(|c| c.ended.is_none_or(|(at, _)| at.elapsed() < SHOW))
            .map(Card::view)
            .collect())
    })
}

#[tauri::command]
pub(crate) async fn app_write_answer(
    app: AppHandle,
    webview: Webview,
    id: String,
    approve: bool,
) -> Result<bool> {
    if !mail_supported(webview) {
        return Err("unavailable");
    }
    let (proposal, approved) = update(&app, |requests| {
        let card = requests
            .0
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or("unavailable")?;
        Ok((Arc::clone(&card.proposal), card.press(approve)?))
    })?;
    changed(&app);
    if let Some(proposal) = approved {
        let owner = app.clone();
        let answer = tauri::async_runtime::spawn_blocking(move || proposal.send(&owner))
            .await
            .unwrap_or(Answer::Uncertain);
        update(&app, |requests| {
            let card = requests
                .0
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or("unavailable")?;
            card.finish(answer);
            Ok(())
        })?;
        changed(&app);
    }
    if proposal.live.upgrade().is_some_and(|relay| relay.updates) {
        tauri::async_runtime::spawn(async move {
            let Ok(notice) = nonce() else { return };
            // Retry only the idempotent inbox notice, never the service call.
            for delay in [0, 1, 3, 10, 30] {
                tokio::time::sleep(Duration::from_secs(delay)).await;
                if proposal.live.strong_count() == 0
                    || update(&app, |requests| {
                        Ok(requests.0.iter().any(|c| c.id == id && c.needs_notice()))
                    }) != Ok(true)
                    || proposal.check(relay::Check::Answered(notice.clone())).await == Some(true)
                {
                    return;
                }
            }
        });
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{AgentIdV1, AgentSpawnParentV1, ProjectIdV1};

    fn proposal(live: &Arc<Relay>) -> Proposal {
        Proposal {
            live: Arc::downgrade(live),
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
        let live = Arc::new(Relay { updates: true });
        let mut queue = Requests::default();
        let start = Instant::now();
        queue.insert(proposal(&live)).unwrap();
        queue.tick(start, start + Duration::from_secs(180));
        let card = &mut queue.0[0];
        assert!(card.status == Status::Waiting);
        assert!(card.press(true).unwrap().is_some());
    }

    #[test]
    fn combining_marks_are_readable_but_hidden_direction_changes_are_visible() {
        let text = "สวัสดี नमस्ते 👩‍💻 ❤️";
        assert_eq!(visible(text), text);
        assert_eq!(visible("a\u{202e}b\u{2066}"), "a\\u{202e}b\\u{2066}");
    }

    #[test]
    fn ticket_only_reads_the_result_and_two_windows_cannot_both_send() {
        let live = Arc::new(Relay { updates: true });
        let mut queue = Requests::default();
        let ticket = queue.insert(proposal(&live)).unwrap();
        assert!(queue.insert(proposal(&live)).is_err());
        let mut card = queue.0.pop().unwrap();
        let p = proposal(&live);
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
        let mut card = guard.into_inner().unwrap();
        card.end(Status::Uncertain);
        assert!(card.press(true).is_err());
        queue.0.push(card);
        queue.insert(p).unwrap();
        assert!(queue.0[1].repeat);
    }

    #[test]
    fn denial_or_desktop_shutdown_never_leave_an_approval() {
        let live = Arc::new(Relay { updates: true });
        let mut queue = Requests::default();
        {
            queue.insert(proposal(&live)).unwrap();
            let card = queue.0.last_mut().unwrap();
            assert!(card.press(false).unwrap().is_none());
            let p = proposal(&live);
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
        queue.insert(proposal(&live)).unwrap();
        drop(live);
        assert!(queue.0.last_mut().unwrap().press(true).is_err());
    }

    #[test]
    fn a_renewal_on_another_connection_keeps_the_request_and_service_data() {
        let live = Arc::new(Relay { updates: true });
        let mut p = proposal(&live);
        let (mut book, id) =
            super::super::accounts::tests::custom_book(&p.address, p.project.clone());
        p.revision = book.find(&id).unwrap().revision;
        p.connection = id;
        let mut requests = Requests::default();
        requests.insert(p).unwrap();
        let card = &mut requests.0[0];
        let p = Arc::clone(&card.proposal);
        super::super::accounts::tests::renew_other(&mut book);
        assert!(p.current(&book));
        assert!(card.press(true).unwrap().is_some());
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
    fn a_renewed_relay_preserves_unsent_answers_only_for_the_original_caller() {
        let live = Arc::new(Relay { updates: true });
        let mut requests = Requests::default();
        requests.insert(proposal(&live)).unwrap();
        requests.0[0].press(false).unwrap();
        requests.insert(proposal(&live)).unwrap();
        drop(live);
        for card in &mut requests.0 {
            card.withdraw();
        }
        let renewed = Arc::new(Relay { updates: true });
        let p = proposal(&renewed);
        let mut other = p.caller.clone();
        other.start_marker = "replacement".into();
        for _ in 0..2 {
            assert!(matches!(
                requests.0[0].collect(&other, &p.project, &p.connection),
                Answer::Uncertain
            ));
            assert!(matches!(
                requests.0[0].collect(&p.caller, &p.project, &p.connection),
                Answer::Declined
            ));
            assert!(matches!(
                requests.0[1].collect(&p.caller, &p.project, &p.connection),
                Answer::Changed
            ));
        }
    }

    #[test]
    fn removing_and_readding_a_project_or_closing_the_stream_invalidates_the_card() {
        let live = Arc::new(Relay { updates: true });
        let mut request = proposal(&live);
        let (mut book, id) =
            super::super::accounts::tests::custom_book(&request.address, request.project.clone());
        request.connection = id.clone();
        request.revision = book.find(&id).unwrap().revision;
        assert!(request.current(&book));
        let mut requests = Requests::default();
        requests.insert(request).unwrap();
        let card = &mut requests.0[0];
        book.edit(&id, |row| row.projects.clear()).unwrap();
        assert!(!card.proposal.current(&book));
        book.edit(&id, |row| {
            row.projects.insert(card.proposal.project.clone());
        })
        .unwrap();
        assert!(!card.proposal.current(&book));
        let mut retry = proposal(&live);
        retry.connection = id;
        retry.revision = book.find(&retry.connection).unwrap().revision;
        assert!(retry.current(&book));
        drop(live);
        assert!(!retry.current(&book));
    }

    #[test]
    fn service_data_is_consumed_once_or_withdrawn_when_the_sign_in_expires() {
        let live = Arc::new(Relay { updates: true });
        let mut requests = Requests::default();
        let p = proposal(&live);
        for withdrawn in [false, true] {
            requests.insert(proposal(&live)).unwrap();
            let card = requests.0.last_mut().unwrap();
            assert!(card.press(true).unwrap().is_some());
            card.finish(Answer::ToolResult(CustomToolResultV1 {
                text: "private".into(),
            }));
            assert!(card.needs_notice());
            if withdrawn {
                card.withdraw();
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
            Proposal::outcome(Err(oauth::Error::Reconnect), false, true),
            Answer::Reconnect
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
