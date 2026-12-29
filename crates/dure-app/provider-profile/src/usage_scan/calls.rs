#[path = "window.rs"]
mod window;

use super::{
    FileStamp, RecentFiles, Resume, ResumePlan, claude_record, codex_conversation_id, codex_tokens,
    read_lines, resume_at, scan_plan,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

// Per-request work and retained memory are separate bounds. Reusing an
// already decoded record must not spend the next request's work budget.
const MAX_CACHED_FILES: usize = 32768;
const MAX_RETAINED_BYTES: usize = 30 * 1024 * 1024;
const MAX_LINE: u64 = 4 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
struct Limits {
    entries: usize,
    files: usize,
    records: usize,
    retained_bytes: usize,
    bytes: u64,
    time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            // Only the deadline limits production work. Tests can also
            // stop deterministically at a directory, file, line or byte.
            entries: usize::MAX,
            files: usize::MAX,
            records: usize::MAX,
            retained_bytes: MAX_RETAINED_BYTES,
            bytes: u64::MAX,
            time: MAX_TIME,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Origin {
    Itself,
    Fork,
    #[default]
    Unknown,
}

pub struct Call {
    pub origin: Origin,
    pub provider: &'static str,
    pub conversation: String,
    pub account: Option<String>,
    pub at: i64,
    pub input: u64,
    pub cached: u64,
    pub cache_write: Option<u64>,
    pub output: u64,
    pub uncertain: bool,
}

#[derive(Default)]
pub struct Scan {
    pub calls: Vec<Call>,
    pub bytes: u64,
    /// If only older files failed, more recent windows can still be complete.
    pub complete_after_ms: Option<i64>,
    pub complete: bool,
    pub resumable: bool,
}

#[derive(Default)]
pub struct CallCache {
    files: HashMap<PathBuf, Log>,
    discovery: Option<Discovery>,
    count_time: Duration,
    limits: Limits,
}

#[derive(Default)]
struct Log {
    stamp: FileStamp,
    resume: Resume,
    conversation: String,
    thread: Option<String>,
    has_writer: bool,
    account: Option<String>,
    origin: Origin,
    spawn_parent: Option<String>,
    parent: Option<String>,
    fork_at: Option<i64>,
    referenced: bool,
    events: Vec<Event>,
    retained: usize,
    baseline: Option<(i64, Counts)>,
    before: u64,
    discarded: Option<i64>,
    oversized: Option<super::Oversized>,
    broken: bool,
    created: u64,
}

type Counts = (u64, u64, u64);
struct Event {
    at: i64,
    counts: Counts,
    last: Option<Box<Counts>>,
    message: Option<Box<str>>,
    session: Option<Box<str>>,
    writes: u64,
    cumulative: bool,
    origin: Origin,
}

fn id(value: Option<&str>) -> Option<String> {
    value
        .filter(|s| !s.is_empty() && s.len() <= 160)
        .map(str::to_owned)
}

type MessageKey = (Box<str>, Option<Box<str>>);
type MessageIndex = HashMap<MessageKey, usize>;

impl Log {
    fn new(provider: &str, path: &Path, stamp: FileStamp) -> Self {
        let conversation = if provider == "codex" {
            codex_conversation_id("", path)
        } else {
            id(path.file_stem().and_then(|s| s.to_str()))
        };
        Self {
            conversation: conversation.unwrap_or_default(),
            created: path
                .metadata()
                .ok()
                .and_then(|m| m.created().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(stamp.mtime, |d| d.as_nanos() as u64),
            ..Self::default()
        }
    }

    fn codex_owner<'a>(&'a self, registered: &dyn Fn(&str) -> bool) -> (&'a str, Origin) {
        if self.origin == Origin::Fork {
            // A Dure worker can have a different thread ID but share its
            // starter's session. Its own binding takes priority.
            if self.has_writer
                && let Some(id) = self.thread.as_deref().filter(|id| registered(id))
            {
                return (id, Origin::Itself);
            }
            if let Some(parent) = self
                .spawn_parent
                .as_deref()
                .or(self.parent.as_deref())
                .filter(|id| registered(id))
            {
                return (parent, Origin::Fork);
            }
        }
        (&self.conversation, self.origin)
    }

    // A wider window invalidates a projection only if it needs an event
    // we discarded. Keep the very last total before the window for deltas.
    fn trim(&mut self, from: i64) {
        if self.events.first().is_none_or(|e| e.at >= from) {
            return;
        }
        self.events.retain(|e| {
            if e.at >= from {
                return true;
            }
            self.retained -= e.retained_bytes();
            self.discarded = Some(self.discarded.map_or(e.at, |t| t.max(e.at)));
            if e.cumulative && self.baseline.is_none_or(|(t, _)| e.at >= t) {
                self.baseline = Some((e.at, e.counts));
            }
            false
        });
        self.events.shrink_to_fit();
    }

    fn push(&mut self, event: Event) {
        self.retained += event.retained_bytes();
        self.events.push(event);
    }

    fn read(&mut self, provider: &str, line: &str, from: i64, messages: &mut MessageIndex) {
        let claude = provider == "claude";
        if !line.contains(if claude { "\"usage\"" } else { "token_count" })
            && (claude || !line.contains("session_meta"))
        {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            self.broken = true;
            return;
        };
        let timestamp = v["timestamp"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp_millis());
        if !claude && v["type"] == "session_meta" {
            if self.thread.is_some() {
                return;
            }
            // SessionMeta.id owns the counters. session_id is shared by
            // every subagent and only identifies the Dure conversation.
            let meta = &v["payload"];
            let writer = id(meta["id"].as_str());
            let session = id(meta["session_id"].as_str());
            self.has_writer = writer.is_some();
            self.parent = id(meta["forked_from_id"]
                .as_str()
                .or_else(|| meta["forked_from"].as_str()));
            if self.parent.is_some() {
                self.fork_at = timestamp;
            }
            self.referenced = meta["history_base"].is_object();
            // A spawned thread may start with empty counters. Only the
            // fork fields above authorize dropping a copied prefix.
            self.spawn_parent = id(meta
                .pointer("/source/subagent/thread_spawn/parent_thread_id")
                .or_else(|| meta.get("parent_thread_id"))
                .or_else(|| meta.pointer("/history_base/thread_id"))
                .and_then(Value::as_str));
            self.origin = if self.parent.is_some()
                || self.spawn_parent.is_some()
                || meta["thread_source"] == "subagent"
                || meta.pointer("/source/subagent").is_some()
                || matches!((&writer, &session), (Some(a), Some(b)) if a != b)
            {
                Origin::Fork
            } else if writer.is_some() && (writer == session || meta["source"] == "cli") {
                Origin::Itself
            } else {
                Origin::Unknown
            };
            self.thread = writer.or_else(|| session.clone());
            if let Some(name) = session.or_else(|| self.thread.clone()) {
                self.conversation = name;
            }
            return;
        }
        let Some(at) = timestamp else {
            self.broken = true;
            return;
        };
        if at < from {
            self.discarded = Some(self.discarded.map_or(at, |t| t.max(at)));
        }
        if claude {
            if at < from {
                return;
            }
            let Some(r) = claude_record(&v) else { return };
            if (r.input, r.output, r.cache_read, r.cache_write) == (0, 0, 0, 0) {
                return;
            }
            let event = Event {
                at,
                counts: (r.input, r.output, r.cache_read),
                last: None,
                message: id(r.id.as_deref().or_else(|| v["uuid"].as_str()))
                    .map(String::into_boxed_str),
                // Most project logs are named for their session. Only pay
                // for an override on messages naming a different owner.
                session: id(v["sessionId"].as_str().filter(|s| *s != self.conversation))
                    .map(String::into_boxed_str),
                writes: r.cache_write,
                cumulative: false,
                origin: match v["isSidechain"].as_bool() {
                    Some(true) => Origin::Fork,
                    _ if id(v["agentId"].as_str()).is_some() => Origin::Fork,
                    Some(false) => Origin::Itself,
                    None => Origin::Unknown,
                },
            };
            // Streaming updates replace one message in place, including
            // after a tail read. Keep different candidate owners separate.
            if let Some(key) = event.key() {
                let index = *messages.entry(key).or_insert(self.events.len());
                if let Some(old) = self.events.get_mut(index) {
                    if prefer_claude(&event, old).unwrap_or(event.at >= old.at) {
                        *old = event;
                    }
                    return;
                }
            }
            self.push(event);
        } else if v
            .pointer("/payload/type")
            .is_none_or(|kind| kind == "token_count")
        {
            let info = &v["payload"]["info"];
            let last = super::codex_last(&v).filter(|_| info["last_token_usage"].is_object());
            let total = info["total_token_usage"]
                .as_object()
                .map(|_| codex_tokens(&info["total_token_usage"]));
            if let Some(counts) = total.or(last) {
                let event = Event::codex(at, counts, last, total.is_some());
                if at < from {
                    if event.cumulative && self.baseline.is_none_or(|(t, _)| at >= t) {
                        self.baseline = Some((at, counts));
                    }
                } else {
                    // Codex can write a total twice, also across the
                    // window's edge. A repeat would misalign a copied fork.
                    let before = match self.events.last() {
                        Some(e) => e.cumulative.then_some(e.counts),
                        None => self.baseline.map(|(_, counts)| counts),
                    };
                    if !event.cumulative || before != Some(counts) {
                        self.push(event);
                    }
                }
            }
        }
    }
}

impl Event {
    fn codex(at: i64, counts: Counts, last: Option<Counts>, cumulative: bool) -> Self {
        Self {
            at,
            counts,
            last: last.map(Box::new),
            message: None,
            session: None,
            writes: 0,
            cumulative,
            origin: Origin::Unknown,
        }
    }
    // Charge the inline slot and the owned allocations. Allow for size
    // class rounding. Event vectors shed spare capacity after each pass.
    fn retained_bytes(&self) -> usize {
        let allocation = |n: usize| n.next_multiple_of(16);
        size_of::<Self>()
            + self.message.as_ref().map_or(0, |s| allocation(s.len()))
            + self.session.as_ref().map_or(0, |s| allocation(s.len()))
            + self
                .last
                .as_ref()
                .map_or(0, |_| allocation(size_of::<Counts>()))
    }

    fn key(&self) -> Option<MessageKey> {
        Some((self.message.clone()?, self.session.clone()))
    }
    fn owner<'a>(&'a self, log: &'a Log) -> &'a str {
        self.session.as_deref().unwrap_or(&log.conversation)
    }
}

pub(super) struct Budget {
    deadline: Instant,
    left: Limits,
    bytes: u64,
    complete: bool,
    resumable: bool,
}

impl Budget {
    pub(super) fn enter(&mut self) -> bool {
        if self.left.entries == 0 || Instant::now() >= self.deadline {
            return false;
        }
        self.left.entries -= 1;
        true
    }

    fn exhausted(&self) -> bool {
        self.left.bytes == 0 || self.left.records == 0 || Instant::now() >= self.deadline
    }
}

type Root = (&'static str, Option<String>, PathBuf);
type Input = (&'static str, PathBuf, FileStamp, Option<String>);

struct Discovery {
    started: Instant,
    to: i64,
    roots: Vec<Root>,
    from: i64,
    index: usize,
    cursor: Option<RecentFiles>,
    inputs: Vec<Input>,
    older: Vec<(PathBuf, FileStamp)>,
    complete: bool,
}

impl Discovery {
    fn advance(&mut self, budget: &mut Budget) -> bool {
        let since = UNIX_EPOCH + Duration::from_millis(self.from.max(0) as u64);
        while let Some((name, account, root)) = self.roots.get(self.index) {
            let walk = self.cursor.get_or_insert_with(|| RecentFiles::new(root));
            // A copied Codex fork can refer to a rollout of any age. Keep
            // its location during discovery, not the history of old files.
            let cutoff = if *name == "codex" { UNIX_EPOCH } else { since };
            walk.visit(cutoff, Some(budget), &mut |path, stamp| {
                if UNIX_EPOCH + Duration::from_nanos(stamp.mtime) < since {
                    if self.older.len() < MAX_CACHED_FILES {
                        self.older.push((path, stamp));
                    }
                } else if self.inputs.len() < MAX_CACHED_FILES {
                    self.inputs.push((*name, path, stamp, account.clone()));
                } else {
                    self.complete = false;
                }
            });
            if !walk.stack.is_empty() {
                return false;
            }
            self.complete &= !walk.failed;
            self.cursor = None;
            self.index += 1;
        }
        true
    }
}

impl CallCache {
    pub fn scan(&mut self, home: &Path, provider: Option<&str>, from: i64, to: i64) -> Scan {
        self.scan_folders(home, provider, from, to, &[])
    }

    pub fn scan_folders(
        &mut self,
        home: &Path,
        provider: Option<&str>,
        from: i64,
        to: i64,
        folders: &[(&'static str, String, PathBuf)],
    ) -> Scan {
        self.scan_bound(
            home,
            provider,
            from..=to,
            folders,
            Instant::now() + self.limits.time,
            &|_, _| None,
        )
    }

    /// The lookup returns the earliest Dure binding for a provider conversation.
    /// Resolve it at count time, including when every event came from the cache.
    pub fn scan_bound(
        &mut self,
        home: &Path,
        provider: Option<&str>,
        window: std::ops::RangeInclusive<i64>,
        folders: &[(&'static str, String, PathBuf)],
        deadline: Instant,
        first_binding: &dyn Fn(&str, &str) -> Option<i64>,
    ) -> Scan {
        let (from, to) = window.into_inner();
        // The snapshot also needs time to deduplicate and difference totals.
        // Use the previous pass as a guide, always leaving time for progress.
        let remaining = deadline.saturating_duration_since(Instant::now());
        let reserve = self
            .count_time
            .saturating_mul(2)
            .max(Duration::from_millis(200));
        let deadline = deadline - reserve.min(remaining / 2);
        let mut budget = Budget {
            deadline,
            resumable: false,
            left: self.limits,
            bytes: 0,
            complete: true,
        };
        let mut roots = vec![
            ("claude", None, home.join(".claude/projects")),
            ("codex", None, home.join(".codex/sessions")),
        ];
        for (name, account, folder) in folders {
            // The normal overlay links to the shared logs. Only a real, private
            // folder can identify a login independently of Dure's history.
            let path = folder.join(if *name == "codex" {
                "sessions"
            } else {
                "projects"
            });
            if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                roots.push((*name, Some(account.clone()), path));
            }
        }
        roots.retain(|(name, _, _)| provider.is_none_or(|p| p == *name));
        let mut discovery = self
            .discovery
            .take()
            .filter(|d| {
                d.roots == roots
                    && d.from <= from
                    && to.saturating_sub(d.to) < 30_000
                    && d.started.elapsed() < Duration::from_secs(30)
            })
            .unwrap_or(Discovery {
                started: Instant::now(),
                to,
                roots,
                from,
                index: 0,
                cursor: None,
                inputs: vec![],
                older: vec![],
                complete: true,
            });
        if !discovery.advance(&mut budget) {
            self.discovery = Some(discovery);
            return Scan {
                calls: vec![],
                bytes: 0,
                complete_after_ms: None,
                complete: false,
                resumable: true,
            };
        }
        budget.complete = discovery.complete;
        let mut inputs = discovery.inputs;
        inputs.retain(|(provider, path, stamp, _)| {
            if stamp.mtime / 1_000_000 >= from.max(0) as u64 {
                return true;
            }
            if *provider == "codex" {
                discovery.older.push((path.clone(), *stamp));
            }
            false
        });
        inputs.sort_by(|a, b| b.2.mtime.cmp(&a.2.mtime).then_with(|| a.1.cmp(&b.1)));
        let mut retained = 0;
        let mut full = false;
        let cap = self.limits.retained_bytes;
        let mut next = HashMap::new();
        // Files are newest first, using the same cutoff as discovery.
        // A failure below this watermark only affects the older window.
        let mut watermark = None;
        for (name, path, stamp, account) in &inputs {
            if budget.complete {
                watermark = Some((stamp.mtime / 1_000_000) as i64);
            }
            let cached = self
                .files
                .remove(path)
                .filter(|log| log.discarded.is_none_or(|t| t < from));
            let plan = scan_plan(path, *stamp, cached.as_ref().map(|c| (c.resume, c.stamp)));
            let mut log = match plan {
                ResumePlan::Full => Log::new(name, path, *stamp),
                _ => cached.unwrap_or_default(),
            };
            log.account.clone_from(account);
            log.trim(from);
            if retained + log.retained > cap {
                full = true;
                budget.complete = false;
                break;
            }
            if plan != ResumePlan::Reuse || log.before > 0 {
                if budget.exhausted() || budget.left.files == 0 {
                    budget.complete = false;
                    budget.resumable = true;
                    if plan != ResumePlan::Full {
                        self.files.insert(path.clone(), log);
                    }
                    break;
                }
                budget.left.files -= 1;
                if plan == ResumePlan::Full
                    && log
                        .seek_window(path, stamp.size, from, *name == "codex", deadline)
                        .is_err()
                {
                    budget.complete = false;
                    continue;
                }
                if log.before > 0 && log.previous_total(path, from, deadline).is_err() {
                    budget.complete = false;
                    continue;
                }
                let start = log.resume.parsed_bytes;
                let bytes = (stamp.size - start).min(budget.left.bytes);
                let mut messages: MessageIndex = log
                    .events
                    .iter()
                    .enumerate()
                    .filter_map(|(i, e)| Some((e.key()?, i)))
                    .collect();
                let mut oversized = log.oversized;
                let consumed = read_lines(path, start, bytes, MAX_LINE, &mut oversized, |line| {
                    if budget.exhausted() {
                        return false;
                    }
                    let before = log.events.len();
                    if let Some(line) = line {
                        log.read(name, line, from, &mut messages);
                    } else {
                        log.broken = true;
                    }
                    if retained + log.retained > cap {
                        // Stop before this record. A smaller window can evict
                        // older messages and resume here without losing it.
                        log.retained -= log.events.pop().unwrap().retained_bytes();
                        full = true;
                        return false;
                    }
                    budget.left.records -= log.events.len() - before;
                    true
                });
                let Ok(end) = consumed else {
                    budget.complete = false;
                    continue;
                };
                budget.bytes += end - start;
                budget.left.bytes -= bytes;
                log.events.shrink_to_fit();
                log.oversized = oversized;
                log.resume = resume_at(path, end);
                log.stamp = *stamp;
                if end < stamp.size && (bytes < stamp.size - start || budget.exhausted() || full) {
                    // A partial projection keeps its own offset. Never charge
                    // the cached prefix again or mark the full file reusable.
                    log.stamp.size = end;
                    budget.resumable |= !full;
                }
                if log.before > 0 {
                    budget.complete = false;
                    budget.resumable = true;
                }
            }
            if log.broken || log.resume.parsed_bytes < stamp.size || log.oversized.is_some() {
                budget.complete = false;
            }
            retained += log.retained;
            next.insert(path.clone(), log);
            if full {
                break;
            }
        }
        // A failure finding a parent baseline can affect even recent calls.
        let files_complete = budget.complete;
        budget.complete = true;
        self.parent_totals(&mut next, &mut inputs, discovery.older, &mut budget);
        if !budget.complete {
            watermark = None;
        }
        budget.complete &= files_complete;
        // Retain warm files excluded by a narrower provider or time filter.
        for (path, mut log) in self.files.drain() {
            log.trim(from);
            if next.len() == MAX_CACHED_FILES || retained + log.retained > cap {
                break;
            }
            retained += log.retained;
            next.insert(path, log);
        }
        self.files = next;
        if full {
            budget.complete = false;
            budget.resumable = false;
        }
        let start = Instant::now();
        let mut scan = self.count(&inputs, budget, from, to, first_binding);
        if !scan.complete {
            scan.complete_after_ms = watermark;
        }
        self.count_time = start.elapsed();
        scan
    }

    fn count(
        &self,
        inputs: &[Input],
        budget: Budget,
        from: i64,
        to: i64,
        first_binding: &dyn Fn(&str, &str) -> Option<i64>,
    ) -> Scan {
        let mut scan = Scan {
            calls: vec![],
            bytes: budget.bytes,
            complete_after_ms: None,
            complete: budget.complete,
            resumable: budget.resumable,
        };
        // Most messages have one owner. Keep that candidate inline instead
        // of allocating a vector for every message on every continuation.
        let expected = inputs
            .iter()
            .filter(|(name, ..)| *name == "claude")
            .filter_map(|(_, path, ..)| self.files.get(path))
            .map(|log| log.events.len())
            .sum();
        let claude_bound =
            |id: &str, at| first_binding("claude", id).is_some_and(|start| start <= at);
        let mut messages: HashMap<&str, (&Log, &Event, bool)> = HashMap::with_capacity(expected);
        let mut anonymous = HashSet::new();
        let mut baselines: HashMap<&str, (i64, Counts)> = HashMap::new();
        let mut threads: HashMap<&str, Vec<Candidate<'_>>> = HashMap::new();
        for (provider, path, stamp, _) in inputs {
            let Some(log) = self.files.get(path) else {
                continue;
            };
            if log.stamp.mtime != stamp.mtime {
                continue;
            }
            if *provider == "claude" {
                for e in &log.events {
                    if let Some(key) = &e.message {
                        messages
                            .entry(key)
                            .and_modify(|owner| select_claude_owner(owner, log, e, &claude_bound))
                            .or_insert((log, e, false));
                    } else if anonymous.insert((e.owner(log), e.at, e.counts, e.writes)) {
                        scan.add(
                            provider,
                            (log, e),
                            (e.owner(log), e.origin),
                            e.counts,
                            from..=to,
                            true,
                        );
                    }
                }
            } else {
                let thread = log.thread.as_deref().unwrap_or_else(|| {
                    if log.conversation.is_empty() {
                        path.to_str().unwrap_or_default()
                    } else {
                        &log.conversation
                    }
                });
                if let Some((at, counts)) = log.baseline
                    && baselines.get(thread).is_none_or(|(t, _)| *t <= at)
                {
                    baselines.insert(thread, (at, counts));
                }
                threads
                    .entry(thread)
                    .or_default()
                    .extend(log.events.iter().map(|e| (log, e)));
            }
        }
        // A copied Claude message can name several sessions. Prefer the
        // session bound when the call happened, then the original file.
        scan.calls.reserve(messages.len());
        for (log, e, uncertain) in messages.into_values() {
            scan.add(
                "claude",
                (log, e),
                (e.owner(log), e.origin),
                e.counts,
                from..=to,
                uncertain,
            );
        }
        for events in threads.values_mut() {
            events.sort_by_key(|(_, e)| e.at);
            let mut unique = HashSet::new();
            events.retain(|(_, e)| unique.insert((e.at, e.counts)));
        }
        for (&thread, events) in &threads {
            let Some((head, _)) = events.first() else {
                continue;
            };
            let parent = head.parent.as_deref().and_then(|id| threads.get(id));
            let mut previous = baselines.get(thread).map(|(_, counts)| *counts);
            let parent_total = head
                .parent
                .as_deref()
                .and_then(|id| baselines.get(id))
                .map(|(_, counts)| *counts);
            let prefix = parent.and_then(|p| copied_prefix(p, events, parent_total, previous));
            // A fresh subagent may identify the root as its parent but
            // start from zero. An unaligned copied fork is ambiguous.
            let fresh_child = head.conversation != thread
                && parent.is_some_and(|p| !p.is_empty())
                && parent_total.is_none()
                && previous.is_none()
                && events[0].1.last.as_deref() == Some(&events[0].1.counts);
            let uncertain =
                head.parent.is_some() && !head.referenced && prefix.is_none() && !fresh_child;
            let inherited = if head.referenced {
                0
            } else {
                prefix.unwrap_or_default()
            };
            for (index, &(log, e)) in events.iter().enumerate() {
                // Difference within one thread before filtering. A copied
                // prefix supplies the baseline. A reset starts fresh.
                let counts = if e.cumulative {
                    match previous.replace(e.counts) {
                        Some(p) if p == e.counts => continue,
                        Some((i, o, c))
                            if e.counts.0 >= i && e.counts.1 >= o && e.counts.2 >= c =>
                        {
                            (e.counts.0 - i, e.counts.1 - o, e.counts.2 - c)
                        }
                        _ => e.last.as_deref().copied().unwrap_or(e.counts),
                    }
                } else {
                    e.counts
                };
                if index < inherited || log.fork_at.is_some_and(|fork| e.at < fork) {
                    continue;
                }
                if counts != (0, 0, 0) {
                    scan.add(
                        "codex",
                        (log, e),
                        log.codex_owner(&|id| first_binding("codex", id).is_some()),
                        counts,
                        from..=to,
                        uncertain || log.conversation.is_empty(),
                    );
                }
            }
        }
        scan
    }
}

type Candidate<'a> = (&'a Log, &'a Event);

// A sidechain can repeat a main-conversation message with the same ID.
fn prefer_claude(new: &Event, old: &Event) -> Option<bool> {
    match (new.origin, old.origin) {
        (Origin::Itself, Origin::Fork) => Some(true),
        (Origin::Fork, Origin::Itself) => Some(false),
        _ => None,
    }
}

fn select_claude_owner<'a>(
    selected: &mut (&'a Log, &'a Event, bool),
    log: &'a Log,
    event: &'a Event,
    bound: &dyn Fn(&str, i64) -> bool,
) {
    let (owner, record, uncertain) = *selected;
    let old = bound(record.owner(owner), record.at);
    let new = bound(event.owner(log), event.at);
    if old != new {
        if new {
            *selected = (log, event, false);
        }
        return;
    }
    selected.2 =
        uncertain || event.owner(log) != record.owner(owner) || log.account != owner.account;
    let rank = |l: &Log, e: &Event| {
        (
            e.at,
            e.counts.1,
            std::cmp::Reverse((l.created, l.stamp.mtime)),
        )
    };
    if prefer_claude(event, record).unwrap_or_else(|| rank(log, event) >= rank(owner, record)) {
        *selected = (log, event, selected.2);
    }
}

// Codex writes fresh timestamps for copied history. Only the leading
// sequence of matching totals is inherited. After divergence a coincident
// total is a real call. Referenced forks do not copy the sequence at all.
fn copied_prefix(
    parent: &[Candidate<'_>],
    child: &[Candidate<'_>],
    parent_total: Option<Counts>,
    child_total: Option<Counts>,
) -> Option<usize> {
    let (mut i, mut j) = (0, 0);
    // The window may cut either or both sequences. Align the retained
    // baseline of one side with a total still visible on the other side.
    let after = |events: &[Candidate<'_>], total: Counts| {
        events
            .iter()
            .position(|(_, e)| e.cumulative && e.counts == total)
            .map(|n| n + 1)
    };
    if parent_total != child_total {
        if let Some(n) = parent_total.and_then(|total| after(child, total)) {
            j = n;
        } else {
            i = after(parent, child_total?)?;
        }
    }
    while let (Some((_, a)), Some((_, b))) = (parent.get(i), child.get(j)) {
        if !a.cumulative || !b.cumulative || a.counts != b.counts {
            break;
        }
        i += 1;
        j += 1;
    }
    // Some(0) is an aligned baseline with no further copied events.
    (i > 0 || j > 0 || parent_total.is_some()).then_some(j)
}

impl Scan {
    fn add(
        &mut self,
        provider: &'static str,
        (log, e): Candidate<'_>,
        (conversation, origin): (&str, Origin),
        (input, output, cached): Counts,
        span: std::ops::RangeInclusive<i64>,
        uncertain: bool,
    ) {
        if span.contains(&e.at) {
            self.calls.push(Call {
                provider,
                conversation: conversation.to_owned(),
                origin,
                account: log.account.clone(),
                at: e.at,
                input: if provider == "codex" {
                    input.saturating_sub(cached)
                } else {
                    input
                },
                cached,
                output,
                cache_write: (provider == "claude").then_some(e.writes),
                uncertain,
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const FROM: i64 = 1_767_225_601_000;
    const TO: i64 = FROM + 10000;

    fn claude(i: u32) -> String {
        format!(
            "{{\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{{\"id\":\"m{i}\",\"usage\":{{\"output_tokens\":1}}}}}}\n"
        )
    }

    #[test]
    fn a_shared_session_id_is_not_a_registered_writer() {
        let mut log = Log::default();
        log.read("codex", r#"{"type":"session_meta","payload":{"session_id":"root","thread_source":"subagent","parent_thread_id":"root"}}"#, FROM, &mut MessageIndex::new());
        assert_eq!(log.codex_owner(&|id| id == "root"), ("root", Origin::Fork));
    }

    #[test]
    fn origins_survive_a_resumed_scan_and_copied_calls_keep_their_source() {
        let temp = tempfile::tempdir().unwrap();
        let write = |path: &str, lines: Vec<Value>| {
            let path = temp.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                path,
                lines
                    .into_iter()
                    .map(|v| format!("{v}\n"))
                    .collect::<String>(),
            )
            .unwrap();
        };
        use serde_json::json;
        let stamp = "2026-01-01T00:00:02Z";
        let message = |id: &str, side: Value| {
            json!({"timestamp":stamp,"sessionId":"root",
            "isSidechain":side,"message":{"id":id,"usage":{"input_tokens":2}}})
        };
        let mut subagent = message("third", Value::Null);
        subagent["agentId"] = json!("sub");
        write(
            ".claude/projects/a.jsonl",
            vec![
                message("first", json!(false)),
                message("unknown", Value::Null),
            ],
        );
        write(
            ".claude/projects/b.jsonl",
            vec![
                message("first", json!(true)),
                message("second", json!(true)),
                subagent,
            ],
        );
        let token = |n| {
            json!({"timestamp":stamp,"type":"event_msg","payload":{"type":"token_count",
            "info":{"total_token_usage":{"input_tokens":n}}}})
        };
        let header = |payload: Value| json!({"type":"session_meta","payload":payload});
        write(
            ".codex/sessions/a.jsonl",
            vec![header(json!({"id":"root","session_id":"root"})), token(2)],
        );
        write(
            ".codex/sessions/b.jsonl",
            vec![
                header(json!({"id":"child","session_id":"root","forked_from_id":"root"})),
                token(2),
                token(4),
                token(6),
            ],
        );
        write(
            ".codex/sessions/c.jsonl",
            vec![header(json!({"id":"root2"})), token(2)],
        );
        for records in [1, usize::MAX] {
            let mut cache = CallCache::default();
            cache.limits.records = records;
            let mut result = cache.scan(temp.path(), None, FROM, TO);
            assert_eq!(result.resumable, records == 1);
            for _ in 0..12 {
                if !result.resumable {
                    break;
                }
                result = cache.scan(temp.path(), None, FROM, TO);
            }
            assert!(result.complete);
            for provider in ["claude", "codex"] {
                let calls: Vec<_> = result
                    .calls
                    .iter()
                    .filter(|c| c.provider == provider)
                    .collect();
                assert_eq!(calls.len(), 4);
                assert!(calls.iter().all(|c| c.input == 2));
                for (origin, expected) in
                    [(Origin::Itself, 1), (Origin::Fork, 2), (Origin::Unknown, 1)]
                {
                    assert_eq!(
                        calls.iter().filter(|c| c.origin == origin).count(),
                        expected,
                        "{provider} {origin:?}"
                    );
                }
            }
        }
    }

    type Figure = (String, i64, u64, u64, Option<u64>, u64);
    fn figures(result: Scan) -> Vec<Figure> {
        let mut rows: Vec<_> = result
            .calls
            .into_iter()
            .map(|c| {
                (
                    c.conversation,
                    c.at,
                    c.input,
                    c.cached,
                    c.cache_write,
                    c.output,
                )
            })
            .collect();
        rows.sort();
        rows
    }

    #[test]
    fn retries_continue_after_record_byte_file_directory_and_time_limits() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join(".claude/projects");
        fs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            fs::write(
                dir.join(format!("{i}.jsonl")),
                claude(i * 2) + &claude(i * 2 + 1),
            )
            .unwrap();
        }
        let size = claude(0).len() as u64;
        for limits in [
            Limits {
                records: 1,
                ..Limits::default()
            },
            Limits {
                bytes: size + 10,
                ..Limits::default()
            },
            Limits {
                files: 1,
                ..Limits::default()
            },
            Limits {
                entries: 1,
                ..Limits::default()
            },
            Limits {
                time: Duration::ZERO,
                ..Limits::default()
            },
        ] {
            let mut cache = CallCache {
                limits,
                ..Default::default()
            };
            let first = cache.scan(temp.path(), None, FROM, TO);
            assert!(!first.complete);
            assert!(first.resumable);
            if cache.limits.records == 1 || cache.limits.bytes == size + 10 {
                assert_eq!(first.calls.len(), 1)
            }
            cache.limits.time = MAX_TIME;
            let mut count = first.calls.len();
            let mut complete = false;
            for _ in 0..10 {
                let result = cache.scan(temp.path(), None, FROM, TO);
                assert!(result.calls.len() >= count);
                count = result.calls.len();
                assert_eq!(result.resumable, !result.complete);
                if result.complete {
                    let once = CallCache::default().scan(temp.path(), None, FROM, TO);
                    assert_eq!(figures(result), figures(once));
                    complete = true;
                    break;
                }
            }
            assert!(complete);
            assert_eq!(count, 6);
            let warm = cache.scan(temp.path(), None, FROM, TO);
            assert_eq!(warm.bytes, 0);
            if warm.complete {
                let once = CallCache::default().scan(temp.path(), None, FROM, TO);
                assert_eq!(figures(warm), figures(once));
            } else {
                // With one entry per request, even a fresh directory
                // listing spans requests although all files are warm.
                assert_eq!(cache.limits.entries, 1);
                assert!(warm.resumable);
            }
        }
    }

    #[test]
    fn the_record_budget_counts_distinct_messages_and_one_pre_window_baseline() {
        let temp = tempfile::tempdir().unwrap();
        let claude_dir = temp.path().join(".claude/projects");
        let codex_dir = temp.path().join(".codex/sessions");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            claude_dir.join("a.jsonl"),
            claude(1).repeat(20) + &claude(2),
        )
        .unwrap();
        let mut log = String::from(
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread\",\"session_id\":\"root\"}}\n",
        );
        for i in 1..=20 {
            log += &format!(
                "{{\"timestamp\":\"2026-01-01T00:00:00.{i:03}Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"total_token_usage\":{{\"input_tokens\":{i}}}}}}}}}\n"
            );
        }
        log += "{\"timestamp\":\"2026-01-01T00:00:02Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"total_token_usage\":{\"input_tokens\":24}}}}\n";
        fs::write(codex_dir.join("b.jsonl"), log).unwrap();
        let mut cache = CallCache::default();
        cache.limits.records = 5;
        let first = cache.scan(temp.path(), None, FROM, TO);
        assert!(first.complete);
        assert_eq!(first.calls.len(), 3);
        assert_eq!(first.calls.iter().map(|c| c.input).sum::<u64>(), 4);
        assert_eq!(
            cache
                .files
                .values()
                .map(|log| log.events.len())
                .sum::<usize>(),
            3
        );
        assert!(
            cache
                .files
                .values()
                .flat_map(|f| &f.events)
                .all(|e| e.at >= FROM)
        );
        assert_eq!(
            cache
                .files
                .values()
                .filter_map(|f| f.baseline)
                .next()
                .unwrap()
                .1
                .0,
            20
        );
        cache.limits = Limits::default();
        let wider = cache.scan(temp.path(), None, FROM - 1000, TO);
        assert_eq!(wider.calls.len(), 23);
        assert_eq!(wider.calls.iter().map(|c| c.input).sum::<u64>(), 24);
    }
    #[test]
    fn a_stale_unfinished_walk_revisits_already_listed_directories() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join(".claude/projects");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(temp.path().join(".codex/sessions")).unwrap();
        let mut cache = CallCache::default();
        cache.limits.entries = 1;
        assert!(cache.scan(temp.path(), None, FROM, TO).resumable);
        fs::write(
            dir.join("new.jsonl"),
            claude(1).replace("00:00:02", "00:00:33"),
        )
        .unwrap();
        cache.limits = Limits::default();
        let result = cache.scan(temp.path(), None, FROM + 31000, TO + 31000);
        assert!(result.complete);
        assert_eq!(result.calls.len(), 1);
    }

    #[test]
    fn a_marker_split_between_requests_still_marks_an_oversized_usage_line() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("large.jsonl");
        let mut carry = None;
        for marker in ["\"usage\"", "token_count", "session_meta"] {
            let line = format!("{}{}\n", "x".repeat(29), marker);
            fs::write(&path, &line).unwrap();
            let mut broken = false;
            for start in [0, 32] {
                read_lines(&path, start, 32, 32, &mut carry, |line| {
                    broken |= line.is_none();
                    true
                })
                .unwrap();
            }
            assert!(broken, "{marker}");
            assert!(carry.is_none());
        }
    }

    #[test]
    fn the_retained_event_budget_is_about_thirty_mib() {
        eprintln!("inline record {} bytes", std::mem::size_of::<Event>());
        let mut cache = CallCache::default();
        assert!(cache.limits.retained_bytes <= 30 * 1024 * 1024);
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join(".claude/projects");
        fs::create_dir_all(&dir).unwrap();
        let early = claude(1).replace("00:00:02", "00:00:01");
        fs::write(dir.join("a.jsonl"), early + &claude(2)).unwrap();
        // Two inline slots fit. Their message IDs push the second over budget.
        cache.limits.retained_bytes = 2 * size_of::<Event>();
        for _ in 0..2 {
            let answer = cache.scan(temp.path(), None, FROM, TO);
            assert!(!answer.complete);
            assert!(!answer.resumable);
            assert_eq!(answer.calls.len(), 1);
        }
        let shorter = cache.scan(temp.path(), None, FROM + 1000, TO);
        assert!(shorter.complete);
        assert_eq!(shorter.calls.len(), 1);
        assert_eq!(shorter.calls[0].at, FROM + 1000);
    }
}
