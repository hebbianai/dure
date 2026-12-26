use super::{
    FileStamp, Resume, ResumePlan, claude_record, codex_conversation_id, codex_tokens, read_lines,
    resume_at, scan_plan,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_FILES: usize = 8192;
const MAX_RECORDS: usize = 131072;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_LINE: u64 = 4 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(4);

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
}

#[derive(Default)]
struct Log {
    stamp: FileStamp,
    resume: Resume,
    conversation: String,
    account: Option<String>,
    parent: Option<String>,
    fork_at: Option<i64>,
    events: Vec<Event>,
    broken: bool,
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

impl Log {
    fn read(&mut self, provider: &str, line: &str) {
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
            if self.parent.is_some() {
                return;
            }
            let meta = &v["payload"];
            if let Some(name) = id(meta["session_id"].as_str().or_else(|| meta["id"].as_str())) {
                self.conversation = name;
                self.parent = id(meta["forked_from_id"]
                    .as_str()
                    .or_else(|| meta["forked_from"].as_str()));
                if self.parent.is_some() {
                    self.fork_at = timestamp;
                }
            }
            return;
        }
        let Some(at) = timestamp else {
            self.broken = true;
            return;
        };
        if claude {
            let Some(r) = claude_record(&v) else { return };
            self.events.push(Event {
                at,
                counts: (r.input, r.output, r.cache_read),
                last: None,
                message: id(r.id.as_deref().or_else(|| v["uuid"].as_str())),
                session: id(v["sessionId"].as_str()),
                writes: Some(r.cache_write),
                cumulative: false,
            });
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
                self.events.push(Event {
                    at,
                    counts,
                    last,
                    message: None,
                    session: None,
                    writes: None,
                    cumulative: total.is_some(),
                });
            }
        }
    }
}

pub(super) struct Budget {
    deadline: Instant,
    bytes: u64,
    records: usize,
    entries: usize,
    pub(super) complete: bool,
}

impl Budget {
    pub(super) fn enter(&mut self) -> bool {
        self.entries += 1;
        if self.entries > 65536 || Instant::now() >= self.deadline {
            self.complete = false;
            return false;
        }
        true
    }

    fn exhausted(&mut self) -> bool {
        let stop = self.bytes >= MAX_BYTES
            || self.records >= MAX_RECORDS
            || Instant::now() >= self.deadline;
        if stop {
            self.complete = false
        }
        stop
    }
}

type Input<'a> = (&'static str, PathBuf, FileStamp, Option<&'a str>);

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
        let mut budget = Budget {
            deadline: Instant::now() + MAX_TIME,
            bytes: 0,
            records: 0,
            entries: 0,
            complete: true,
        };
        let mut inputs = Vec::new();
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
                roots.push((*name, Some(account.as_str()), path));
            }
        }
        for (name, account, root) in roots {
            if provider.is_some_and(|p| p != name) {
                continue;
            }
            let since = std::time::UNIX_EPOCH + Duration::from_millis(from.max(0) as u64);
            super::recent_files(&root, since, Some(&mut budget), &mut |path, stamp| {
                inputs.push((name, path, stamp, account));
            });
        }
        inputs.sort_by(|a, b| b.2.mtime.cmp(&a.2.mtime).then_with(|| a.1.cmp(&b.1)));
        if inputs.len() > MAX_FILES {
            budget.complete = false;
            inputs.truncate(MAX_FILES)
        }
        let mut next = HashMap::new();
        for (name, path, stamp, account) in &inputs {
            if budget.exhausted() {
                break;
            }
            let cached = self.files.remove(path);
            let plan = scan_plan(path, *stamp, cached.as_ref().map(|c| (c.resume, c.stamp)));
            let mut log = match plan {
                ResumePlan::Full => Log {
                    conversation: if *name == "codex" {
                        codex_conversation_id("", path)
                    } else {
                        id(path.file_stem().and_then(|s| s.to_str()))
                    }
                    .unwrap_or_default(),
                    ..Log::default()
                },
                _ => cached.unwrap_or_default(),
            };
            log.account = account.map(str::to_owned);
            budget.records += log.events.len();
            if budget.records > MAX_RECORDS {
                budget.complete = false;
                break;
            }
            if plan != ResumePlan::Reuse {
                let start = log.resume.parsed_bytes;
                let bytes = (stamp.size - start).min(MAX_BYTES - budget.bytes);
                let consumed = read_lines(path, start, bytes, MAX_LINE, |line| {
                    if budget.exhausted() {
                        return false;
                    }
                    let before = log.events.len();
                    if let Some(line) = line {
                        log.read(name, line)
                    } else {
                        log.broken = true
                    }
                    budget.records += log.events.len() - before;
                    true
                });
                budget.bytes += bytes;
                let Ok(end) = consumed else {
                    budget.complete = false;
                    continue;
                };
                log.resume = resume_at(path, end);
                log.stamp = *stamp;
                if end < stamp.size && (bytes < stamp.size - start || budget.exhausted()) {
                    // Resume a capped scan even when the file stays unchanged.
                    log.stamp.size = end;
                }
            }
            if log.broken || log.resume.parsed_bytes < stamp.size {
                budget.complete = false
            }
            next.insert(path.clone(), log);
        }
        // Retain warm files excluded by a narrower provider or time filter.
        let mut retained = 0;
        for (path, log) in self.files.drain() {
            if next.len() == MAX_FILES || budget.records + retained + log.events.len() > MAX_RECORDS
            {
                break;
            }
            retained += log.events.len();
            next.insert(path, log);
        }
        self.files = next;
        self.count(&inputs, budget, from, to)
    }

    fn count(&self, inputs: &[Input<'_>], budget: Budget, from: i64, to: i64) -> Scan {
        let mut scan = Scan {
            calls: Vec::new(),
            bytes: budget.bytes,
            complete: budget.complete,
        };
        let mut messages = HashMap::new();
        let mut anonymous = HashSet::new();
        let mut sessions: HashMap<&str, Vec<(&Log, &Event)>> = HashMap::new();
        let mut parents = HashMap::new();
        for (provider, path, stamp, _) in inputs {
            let Some(log) = self.files.get(path) else {
                continue;
            };
            if log.stamp.mtime != stamp.mtime {
                continue;
            }
            if *provider == "claude" {
                for e in &log.events {
                    // Claude rewrites a message as it streams. Keep the final
                    // counts per message ID across resumes and copied forks.
                    if let Some(key) = &e.message {
                        let kept = messages.entry(key).or_insert((log, e, false));
                        kept.2 |= e.session.as_ref().unwrap_or(&log.conversation)
                            != kept.1.session.as_ref().unwrap_or(&kept.0.conversation)
                            || log.account != kept.0.account;
                        if (e.at, e.counts.1) > (kept.1.at, kept.1.counts.1)
                            || (e.at == kept.1.at && std::ptr::eq(log, kept.0))
                        {
                            *kept = (log, e, kept.2)
                        }
                    } else if anonymous.insert((
                        e.session.as_ref().unwrap_or(&log.conversation),
                        e.at,
                        e.counts,
                        e.writes,
                    )) {
                        scan.add(provider, log, e, e.counts, from..=to, true);
                    }
                }
            } else {
                let session = log.conversation.as_str();
                if let Some(parent) = &log.parent {
                    parents.insert(session, parent.as_str());
                }
                let key = if session.is_empty() {
                    path.to_str().unwrap_or_default()
                } else {
                    session
                };
                sessions
                    .entry(key)
                    .or_default()
                    .extend(log.events.iter().map(|e| (log, e)));
            }
        }
        for (log, e, uncertain) in messages.into_values() {
            scan.add("claude", log, e, e.counts, from..=to, uncertain);
        }
        // Codex totals include cached input. Difference successive totals
        // *before* filtering by time. A reset starts a new baseline. A fork
        // copies its parent's prefix: use it as a baseline, never as new work.
        let mut seen = HashSet::new();
        for (&session, events) in &sessions {
            for (_, e) in events {
                seen.insert((session, e.at, e.counts));
            }
        }
        for (session, mut events) in sessions {
            events.sort_by_key(|(_, e)| e.at);
            let mut unique = HashSet::new();
            events.retain(|(_, e)| unique.insert((e.at, e.counts)));
            let mut previous = None;
            for (log, e) in events {
                let counts = if e.cumulative {
                    let prev = previous.replace(e.counts);
                    match prev {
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
                if log.fork_at.is_some_and(|fork| e.at < fork)
                    || parents
                        .get(session)
                        .is_some_and(|p| seen.contains(&(*p, e.at, e.counts)))
                {
                    continue;
                }
                if counts != (0, 0, 0) {
                    scan.add(
                        "codex",
                        log,
                        e,
                        counts,
                        from..=to,
                        log.conversation.is_empty(),
                    );
                }
            }
        }
        scan
    }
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
