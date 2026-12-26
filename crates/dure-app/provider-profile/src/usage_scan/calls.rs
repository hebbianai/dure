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
const MAX_CACHED_RECORDS: usize = 524288;
const MAX_LINE: u64 = 4 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
struct Limits {
    entries: usize,
    files: usize,
    records: usize,
    bytes: u64,
    time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 65536,
            files: 8192,
            records: 131072,
            bytes: 512 * 1024 * 1024,
            time: MAX_TIME,
        }
    }
}

pub struct Call {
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

pub struct Scan {
    pub calls: Vec<Call>,
    pub bytes: u64,
    pub complete: bool,
}

#[derive(Default)]
pub struct CallCache {
    files: HashMap<PathBuf, Log>,
    discovery: Option<Discovery>,
    limits: Limits,
}

#[derive(Default)]
struct Log {
    stamp: FileStamp,
    resume: Resume,
    conversation: String,
    thread: Option<String>,
    account: Option<String>,
    parent: Option<String>,
    fork_at: Option<i64>,
    referenced: bool,
    events: Vec<Event>,
    discarded: Option<i64>,
    oversized: Option<bool>,
    broken: bool,
    created: u64,
}

type Counts = (u64, u64, u64);
struct Event {
    at: i64,
    counts: Counts,
    last: Option<Counts>,
    message: Option<String>,
    session: Option<String>,
    writes: Option<u64>,
    cumulative: bool,
}

fn id(value: Option<&str>) -> Option<String> {
    value
        .filter(|s| !s.is_empty() && s.len() <= 160)
        .map(str::to_owned)
}

type MessageIndex = HashMap<(String, Option<String>), usize>;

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

    // A wider window invalidates a projection only if it needs an event
    // we discarded. Keep the very last total before the window for deltas.
    fn trim(&mut self, from: i64) {
        if self.events.first().is_none_or(|e| e.at >= from)
            || (self.events[0].cumulative && self.events.get(1).is_none_or(|e| e.at >= from))
        {
            return;
        }
        let mut baseline = None;
        self.events.retain(|e| {
            if e.at >= from {
                return true;
            }
            self.discarded = Some(self.discarded.map_or(e.at, |t| t.max(e.at)));
            if e.cumulative && baseline.is_none_or(|(t, _)| e.at >= t) {
                baseline = Some((e.at, e.counts));
            }
            false
        });
        if let Some((at, counts)) = baseline {
            self.events.insert(0, Event::codex(at, counts, None, true));
        }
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
            self.thread = id(meta["id"].as_str()).or_else(|| id(meta["session_id"].as_str()));
            if let Some(name) = id(meta["session_id"].as_str()).or_else(|| self.thread.clone()) {
                self.conversation = name;
            }
            self.parent = id(meta["forked_from_id"]
                .as_str()
                .or_else(|| meta["forked_from"].as_str()));
            if self.parent.is_some() {
                self.fork_at = timestamp;
            }
            self.referenced = meta["history_base"].is_object();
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
                message: id(r.id.as_deref().or_else(|| v["uuid"].as_str())),
                session: id(v["sessionId"].as_str()),
                writes: Some(r.cache_write),
                cumulative: false,
            };
            // Streaming updates replace one message in place, including
            // after a tail read. Keep different candidate owners separate.
            if let Some(key) = event.key() {
                let index = *messages.entry(key).or_insert(self.events.len());
                if let Some(old) = self.events.get_mut(index) {
                    if event.at >= old.at {
                        *old = event;
                    }
                    return;
                }
            }
            self.events.push(event);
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
                    if event.cumulative {
                        if let Some(old) = self.events.first_mut().filter(|e| e.at < from) {
                            if at >= old.at {
                                *old = event;
                            }
                        } else {
                            self.events.insert(0, event);
                        }
                    }
                } else if !(event.cumulative
                    && self
                        .events
                        .last()
                        .is_some_and(|e| e.cumulative && e.counts == counts))
                {
                    self.events.push(event);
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
            last,
            message: None,
            session: None,
            writes: None,
            cumulative,
        }
    }
    fn key(&self) -> Option<(String, Option<String>)> {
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
    roots: Vec<Root>,
    from: i64,
    index: usize,
    cursor: Option<RecentFiles>,
    inputs: Vec<Input>,
    complete: bool,
}

impl Discovery {
    fn advance(&mut self, budget: &mut Budget) -> bool {
        let since = UNIX_EPOCH + Duration::from_millis(self.from.max(0) as u64);
        while let Some((name, account, root)) = self.roots.get(self.index) {
            let walk = self.cursor.get_or_insert_with(|| RecentFiles::new(root));
            walk.visit(since, Some(budget), &mut |path, stamp| {
                if self.inputs.len() < MAX_CACHED_FILES {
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
        self.scan_bound(home, provider, from, to, folders, &|_, _| false)
    }

    pub fn scan_bound(
        &mut self,
        home: &Path,
        provider: Option<&str>,
        from: i64,
        to: i64,
        folders: &[(&'static str, String, PathBuf)],
        claude_bound: &dyn Fn(&str, i64) -> bool,
    ) -> Scan {
        let mut budget = Budget {
            deadline: Instant::now() + self.limits.time,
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
            .filter(|d| d.roots == roots && d.from <= from)
            .unwrap_or(Discovery {
                roots,
                from,
                index: 0,
                cursor: None,
                inputs: vec![],
                complete: true,
            });
        if !discovery.advance(&mut budget) {
            self.discovery = Some(discovery);
            return Scan {
                calls: vec![],
                bytes: 0,
                complete: false,
            };
        }
        budget.complete = discovery.complete;
        let mut inputs = discovery.inputs;
        inputs.retain(|(_, _, stamp, _)| stamp.mtime / 1_000_000 >= from.max(0) as u64);
        inputs.sort_by(|a, b| b.2.mtime.cmp(&a.2.mtime).then_with(|| a.1.cmp(&b.1)));
        let mut retained = 0;
        let mut next = HashMap::new();
        for (name, path, stamp, account) in &inputs {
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
            if retained + log.events.len() > MAX_CACHED_RECORDS {
                budget.complete = false;
                break;
            }
            if plan != ResumePlan::Reuse {
                if budget.exhausted() || budget.left.files == 0 {
                    budget.complete = false;
                    if plan != ResumePlan::Full {
                        self.files.insert(path.clone(), log);
                    }
                    break;
                }
                budget.left.files -= 1;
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
                    if budget.exhausted() || retained + log.events.len() >= MAX_CACHED_RECORDS {
                        return false;
                    }
                    let before = log.events.len();
                    if let Some(line) = line {
                        log.read(name, line, from, &mut messages);
                    } else {
                        log.broken = true;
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
                log.oversized = oversized;
                log.resume = resume_at(path, end);
                log.stamp = *stamp;
                if end < stamp.size
                    && (bytes < stamp.size - start
                        || budget.exhausted()
                        || retained + log.events.len() >= MAX_CACHED_RECORDS)
                {
                    // A partial projection keeps its own offset. Never charge
                    // the cached prefix again or mark the full file reusable.
                    log.stamp.size = end;
                }
            }
            if log.broken || log.resume.parsed_bytes < stamp.size || log.oversized.is_some() {
                budget.complete = false;
            }
            retained += log.events.len();
            next.insert(path.clone(), log);
        }
        // Retain warm files excluded by a narrower provider or time filter.
        for (path, log) in self.files.drain() {
            if next.len() == MAX_CACHED_FILES || retained + log.events.len() > MAX_CACHED_RECORDS {
                break;
            }
            retained += log.events.len();
            next.insert(path, log);
        }
        self.files = next;
        self.count(&inputs, budget, from, to, claude_bound)
    }

    fn count(
        &self,
        inputs: &[Input],
        budget: Budget,
        from: i64,
        to: i64,
        claude_bound: &dyn Fn(&str, i64) -> bool,
    ) -> Scan {
        let mut scan = Scan {
            calls: vec![],
            bytes: budget.bytes,
            complete: budget.complete,
        };
        let mut messages: HashMap<&str, Vec<Candidate<'_>>> = HashMap::new();
        let mut anonymous = HashSet::new();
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
                        messages.entry(key).or_default().push((log, e));
                    } else if anonymous.insert((e.owner(log), e.at, e.counts, e.writes)) {
                        scan.add(provider, log, e, e.counts, from..=to, true);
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
                threads
                    .entry(thread)
                    .or_default()
                    .extend(log.events.iter().map(|e| (log, e)));
            }
        }
        // A copied Claude message can name several sessions. Prefer the
        // session bound when the call happened, then the original file.
        for candidates in messages.into_values() {
            let (log, e, uncertain) = claude_owner(&candidates, claude_bound);
            scan.add("claude", log, e, e.counts, from..=to, uncertain);
        }
        for events in threads.values_mut() {
            events.sort_by_key(|(_, e)| e.at);
            let mut unique = HashSet::new();
            events.retain(|(_, e)| unique.insert((e.at, e.counts)));
        }
        for events in threads.values() {
            let Some((head, _)) = events.first() else {
                continue;
            };
            let parent = head.parent.as_deref().and_then(|id| threads.get(id));
            let inherited = if head.referenced {
                0
            } else {
                parent.map_or(0, |p| copied_prefix(p, events, from))
            };
            let missing = head.parent.is_some() && parent.is_none_or(Vec::is_empty);
            let mut previous = None;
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
                        _ => e.last.unwrap_or(e.counts),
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
                        log,
                        e,
                        counts,
                        from..=to,
                        missing || log.conversation.is_empty(),
                    );
                }
            }
        }
        scan
    }
}

type Candidate<'a> = (&'a Log, &'a Event);

fn claude_owner<'a>(
    candidates: &[Candidate<'a>],
    bound: &dyn Fn(&str, i64) -> bool,
) -> (&'a Log, &'a Event, bool) {
    if let [(log, event)] = candidates {
        return (log, event, false);
    }
    let &(owner, record) = candidates
        .iter()
        .max_by_key(|(log, event)| {
            (
                bound(event.owner(log), event.at),
                event.at,
                event.counts.1,
                std::cmp::Reverse((log.created, log.stamp.mtime)),
            )
        })
        .expect("message has at least one candidate");
    let covered = bound(record.owner(owner), record.at);
    let ambiguous = candidates.iter().any(|(log, event)| {
        (event.owner(log) != record.owner(owner) || log.account != owner.account)
            && bound(event.owner(log), event.at) == covered
    });
    (owner, record, ambiguous)
}

// Codex writes fresh timestamps for copied history. Only the leading
// sequence of matching totals is inherited. After divergence a coincident
// total is a real call. Referenced forks do not copy the sequence at all.
fn copied_prefix(parent: &[Candidate<'_>], child: &[Candidate<'_>], from: i64) -> usize {
    let Some((_, first)) = parent.first() else {
        return 0;
    };
    let Some((_, start)) = child.first() else {
        return 0;
    };
    let (mut i, mut j) = (0, 0);
    // One side may have collapsed its old history into a single baseline.
    if first.at < from && start.at >= from {
        j = child
            .iter()
            .position(|(_, e)| e.counts == first.counts)
            .unwrap_or(0);
    } else if start.at < from && first.at >= from {
        i = parent
            .iter()
            .position(|(_, e)| e.counts == start.counts)
            .unwrap_or(0);
    }
    while let (Some((_, a)), Some((_, b))) = (parent.get(i), child.get(j)) {
        if !a.cumulative || !b.cumulative || a.counts != b.counts {
            break;
        }
        i += 1;
        j += 1;
    }
    j
}
impl Scan {
    fn add(
        &mut self,
        provider: &'static str,
        log: &Log,
        e: &Event,
        (input, output, cached): Counts,
        span: std::ops::RangeInclusive<i64>,
        uncertain: bool,
    ) {
        if span.contains(&e.at) {
            self.calls.push(Call {
                provider,
                conversation: e.session.as_ref().unwrap_or(&log.conversation).clone(),
                account: log.account.clone(),
                at: e.at,
                input: if provider == "codex" {
                    input.saturating_sub(cached)
                } else {
                    input
                },
                cached,
                output,
                cache_write: e.writes,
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
                if result.complete {
                    complete = true;
                    break;
                }
            }
            assert!(complete);
            assert_eq!(count, 6);
            assert_eq!(cache.scan(temp.path(), None, FROM, TO).bytes, 0);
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
            4
        );
        cache.limits = Limits::default();
        let wider = cache.scan(temp.path(), None, FROM - 1000, TO);
        assert_eq!(wider.calls.len(), 23);
        assert_eq!(wider.calls.iter().map(|c| c.input).sum::<u64>(), 24);
    }
}
