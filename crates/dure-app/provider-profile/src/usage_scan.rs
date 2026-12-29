//! Shared provider usage log reader and append-only scan cache policy.
//! Desktop keeps daily and rate-limit projections on disk. Agent attribution
//! needs exact event times and running totals, kept only in backend memory.
use dure_provider_transcript::visit_metadata_lines;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "usage_scan/calls.rs"]
mod calls;
pub use calls::{Call, CallCache, Origin, Scan};

/// 파일이 바뀌었는지 판정하는 지문. 내용 해시가 아니라 메타데이터인 이유는
/// 내용을 읽는 순간 캐시의 목적이 사라지기 때문이다.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct FileStamp {
    #[serde(rename = "m", alias = "mtime")]
    pub mtime: u64,
    #[serde(rename = "s", alias = "size")]
    pub size: u64,
}

impl FileStamp {
    pub fn of(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        Some(FileStamp {
            mtime,
            size: meta.len(),
        })
    }

    pub fn modified_seconds(self) -> u64 {
        self.mtime / 1_000_000_000
    }
}

/// Claude 로그 한 줄에서 뽑은 usage 레코드.
///
/// id는 파일을 가로지르는 중복 제거 키라 보관한다. 날짜가 아니라 **전체
/// 타임스탬프**를 담는 이유는 캐시가 창에 종속되지 않게 하기 위해서다 —
/// 배지는 5시간, 설정은 N일 창을 쓰는데 날짜만 남기면 5시간 창에서 하루치가
/// 통째로 딸려 들어온다. 창 필터는 읽는 쪽이 건다.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeRecord {
    #[serde(rename = "i", alias = "id")]
    pub id: Option<String>,
    #[serde(rename = "n", alias = "input")]
    pub input: u64,
    #[serde(rename = "o", alias = "output")]
    pub output: u64,
    #[serde(rename = "r", alias = "cache_read")]
    pub cache_read: u64,
    #[serde(rename = "w", alias = "cache_write")]
    pub cache_write: u64,
    #[serde(rename = "t", alias = "ts")]
    pub ts: String,
}

/// 캐시 항목의 재개 지점.
///
/// `parsed_bytes`는 **마지막 완결 줄 다음** 오프셋이다. 쓰는 중인 파일은
/// 마지막 줄이 잘려 있을 수 있으므로, 여기서 개행까지만 인정하지 않으면
/// 다음 스캔이 반 토막 줄을 이어 붙여 레코드를 잃는다.
///
/// `head`는 앞 4KB 지문이다. append-only라는 가정이 깨졌을 때(회전·재작성)
/// 꼬리만 읽으면 조용히 남의 파일을 이어 붙이게 된다 — 그 경우를 잡는다.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resume {
    #[serde(rename = "p", alias = "parsed_bytes")]
    pub parsed_bytes: u64,
    #[serde(rename = "h", alias = "head")]
    pub head: u64,
}

/// 캐시 항목을 어떻게 쓸지.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ResumePlan {
    /// 지문이 그대로 — 파일을 아예 열지 않는다.
    Reuse,
    /// append-only로 자랐다 — 이 오프셋부터 끝까지만 읽는다.
    Tail(u64),
    /// 처음부터 다시 (캐시 없음·절단·재작성).
    Full,
}

/// 지문과 앞부분이 맞을 때만 꼬리 읽기를 허용한다.
///
/// 크기가 줄었으면 절단/회전이고, 앞 4KB가 달라졌으면 다른 파일이 같은
/// 이름을 차지한 것이다. 둘 다 이어 붙이면 없던 사용량이 생긴다.
pub fn resume_plan(cached: Option<(Resume, FileStamp)>, now: FileStamp, head: u64) -> ResumePlan {
    let Some((resume, was)) = cached else {
        return ResumePlan::Full;
    };
    if was == now {
        return ResumePlan::Reuse;
    }
    if resume.head != head || now.size < resume.parsed_bytes {
        return ResumePlan::Full;
    }
    ResumePlan::Tail(resume.parsed_bytes)
}

/// 앞부분 지문에 쓸 길이. 이어 붙이기 전 "같은 파일이 맞는지"만 보므로
/// 암호학적 강도가 필요 없고, 수백 MB 파일에서도 4KB만 읽으면 된다.
const HEAD_LEN: u64 = 4096;

/// 이 재개 지점에 대응하는 지문 길이.
///
/// **고정 길이여야 한다.** 처음엔 "읽을 수 있는 만큼"을 해싱했는데, 그러면
/// 4KB보다 작은 파일은 한 줄만 덧붙어도 지문이 달라져 꼬리 읽기가 영영
/// 안 걸린다(테스트가 잡았다). 이미 파싱한 구간 안에서 고정 길이를 잡으면
/// append로는 절대 변하지 않는다.
fn head_len_for(parsed_bytes: u64) -> u64 {
    parsed_bytes.min(HEAD_LEN)
}

/// 파일 앞 `len` 바이트의 지문. 파일이 그보다 짧으면 0 — 호출자는 전체
/// 재파싱으로 폴백한다(짧아졌다는 것 자체가 절단 신호다).
pub fn head_fingerprint_of(path: &Path, len: u64) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    if len == 0 {
        return 0;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return 0;
    };
    let mut buf = vec![0u8; len as usize];
    let mut filled = 0usize;
    // read는 짧게 돌려줄 수 있다 — 요청한 길이를 채우거나 EOF일 때까지 읽는다.
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => return 0, // 요청 길이에 못 미친다 = 짧아졌다
            Ok(n) => filled += n,
            Err(_) => return 0,
        }
    }
    let mut hasher = DefaultHasher::new();
    buf.hash(&mut hasher);
    hasher.finish()
}

/// 이 재개 지점을 검증할 때 쓸 지문.
pub fn head_fingerprint(path: &Path, resume: Resume) -> u64 {
    head_fingerprint_of(path, head_len_for(resume.parsed_bytes))
}

/// 새로 기록할 재개 지점 — 오프셋과 그에 맞는 지문을 함께 만든다.
pub fn resume_at(path: &Path, parsed_bytes: u64) -> Resume {
    Resume {
        parsed_bytes,
        head: head_fingerprint_of(path, head_len_for(parsed_bytes)),
    }
}

/// 줄 단위로 읽어 `marker`가 든 줄만 넘긴다.
///
/// read_to_string은 파일 하나를 통째로 메모리에 올린다 — Codex 세션 로그는
/// 수백 MB짜리도 있어서 그 자체로 문제였다. BufReader는 줄 하나씩만 든다.
/// UTF-8이 깨진 줄은 건너뛴다(read_to_string이면 파일 전체를 잃었다).
pub fn for_each_marked_line<F>(path: &Path, marker: &str, f: F)
where
    F: FnMut(&str),
{
    let _ = for_each_marked_line_from(path, 0, marker, f);
}

/// `from` 바이트부터 읽어 `marker`가 든 줄만 넘기고, **마지막 완결 줄 다음**
/// 오프셋을 돌려준다.
///
/// 반환값이 파일 크기가 아니라 개행 기준인 것이 핵심이다. 로그는 쓰이는
/// 도중에도 읽히므로 마지막 줄이 잘려 있을 수 있고, 거기까지 읽었다고
/// 기록하면 다음 스캔이 남은 반쪽을 새 줄로 오해해 레코드를 잃는다.
///
/// 개행으로 끝나지 않은 마지막 줄은 **레코드로 세지 않는다.** 세면서 오프셋을
/// 전진시키지 않으면 다음 스캔이 같은 줄을 또 센다 — Codex는 합산이라 그대로
/// 이중 계상이 된다. 반대로 전진시키면 쓰는 중이던 줄의 나머지를 잃는다.
/// 둘 다 틀리므로 완결될 때까지 기다린다. 기록기가 `{...}\n`을 한 번에 쓰므로
/// 다음 스캔이면 잡힌다.
pub fn for_each_marked_line_from<F>(path: &Path, from: u64, marker: &str, mut f: F) -> u64
where
    F: FnMut(&str),
{
    visit_metadata_lines(path, from, |line, terminated| {
        if let Some(line) = line.filter(|l| terminated && l.contains(marker)) {
            f(line);
        }
        true
    })
    .unwrap_or(from)
}

// Only a possible marker prefix can cross a chunk or request boundary.
// Never keep conversation bytes in the cache.
const MARKERS: [&[u8]; 4] = [
    b"\"usage\"",
    b"token_count",
    b"session_meta",
    b"turn_context",
];

#[derive(Clone, Copy, Default)]
struct Oversized {
    marked: bool,
    prefix: &'static [u8],
}

impl Oversized {
    fn scan(self, bytes: &[u8]) -> Self {
        if self.marked {
            return self;
        }
        let mut next = Self::default();
        for marker in MARKERS {
            // skip_until searches bytes without decoding a split UTF-8
            // sequence or checking every possible window in a large line.
            let mut rest = bytes;
            while !rest.is_empty() {
                let _ = rest.skip_until(marker[0]);
                if rest.starts_with(&marker[1..]) {
                    next.marked = true;
                    return next;
                }
            }
            for n in (next.prefix.len() + 1..marker.len()).rev() {
                if bytes.ends_with(&marker[..n]) {
                    next.prefix = &marker[..n];
                    break;
                }
            }
        }
        next
    }
}

// Stop at the stamped size. A partial ordinary record is replayed from
// its start. Skip oversized records in chunks even across requests.
fn read_lines(
    path: &Path,
    from: u64,
    bytes: u64,
    line_limit: u64,
    oversized: &mut Option<Oversized>,
    mut visit: impl FnMut(Option<&str>) -> bool,
) -> std::io::Result<u64> {
    let mut file = fs::File::open(path)?;
    if from > 0 {
        file.seek(SeekFrom::Start(from))?;
    }
    let mut reader =
        BufReader::with_capacity(bytes.clamp(8192, 128 * 1024) as usize, file.take(bytes));
    let mut consumed = from;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if let Some(previous) = oversized {
            buf.extend_from_slice(previous.prefix);
        }
        let n = match reader.by_ref().take(line_limit).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let ends = buf.ends_with(b"\n");
        let mut next = None;
        let line = if oversized.is_some() || (!ends && n as u64 == line_limit) {
            let state = oversized.unwrap_or_default().scan(&buf);
            if !ends {
                next = Some(state);
            }
            (!ends || !state.marked).then_some("")
        } else if ends {
            std::str::from_utf8(&buf[..n - 1])
                .ok()
                .map(|l| l.strip_suffix('\r').unwrap_or(l))
        } else {
            break;
        };
        if !visit(line) {
            break;
        }
        *oversized = next;
        consumed += n as u64;
    }
    Ok(consumed)
}

/// The desktop follows linked project directories. Backend reads skip
/// links, including overlays pointing back to the same shared logs.
pub fn recent_jsonl(dir: &Path, since: SystemTime, out: &mut Vec<PathBuf>) {
    visit_recent_jsonl(dir, since, |path, _| out.push(path));
}

/// Feed desktop scans one stamped path at a time, in directory order.
pub fn visit_recent_jsonl(
    dir: &Path,
    since: SystemTime,
    mut visit: impl FnMut(PathBuf, FileStamp),
) {
    RecentFiles::new(dir).visit(since, None, &mut visit);
}

// Keep the directory cursor if a backend request runs out of entries or
// time. Restarting at the first entry would starve every later directory.
struct RecentFiles {
    stack: Vec<fs::ReadDir>,
    failed: bool,
}

impl RecentFiles {
    fn new(dir: &Path) -> Self {
        match fs::read_dir(dir) {
            Ok(entries) => Self {
                stack: vec![entries],
                failed: false,
            },
            Err(e) => Self {
                stack: vec![],
                failed: e.kind() != std::io::ErrorKind::NotFound,
            },
        }
    }

    fn visit(
        &mut self,
        since: SystemTime,
        mut budget: Option<&mut calls::Budget>,
        visit: &mut impl FnMut(PathBuf, FileStamp),
    ) {
        while let Some(entries) = self.stack.last_mut() {
            if budget.as_deref_mut().is_some_and(|b| !b.enter()) {
                return;
            }
            let Some(item) = entries.next() else {
                self.stack.pop();
                continue;
            };
            let Ok((path, kind)) = item.and_then(|e| Ok((e.path(), e.file_type()?))) else {
                self.failed = true;
                continue;
            };
            if kind.is_dir() || (budget.is_none() && kind.is_symlink() && path.is_dir()) {
                match fs::read_dir(path) {
                    Ok(entries) if budget.is_none() || self.stack.len() < 128 => {
                        self.stack.push(entries)
                    }
                    _ => self.failed = true,
                }
            } else if (kind.is_file() || budget.is_none())
                && path.extension().is_some_and(|x| x == "jsonl")
            {
                if let Some(stamp) = FileStamp::of(&path) {
                    if UNIX_EPOCH + std::time::Duration::from_nanos(stamp.mtime) >= since {
                        visit(path, stamp)
                    }
                } else {
                    self.failed = true;
                }
            }
        }
    }
}
fn u64_at(v: &serde_json::Value, key: &str) -> u64 {
    v.get(key).and_then(|x| x.as_u64()).unwrap_or(0)
}

/// 파일의 `from` 바이트 이후 usage 레코드와, 마지막 완결 줄 다음 오프셋.
/// 창 필터를 여기서 걸면 캐시가 창에 종속돼 기간을 바꿀 때마다 무효가 된다.
pub fn parse_claude_records_from(path: &Path, from: u64) -> (Vec<ClaudeRecord>, u64) {
    let mut out: Vec<ClaudeRecord> = Vec::new();
    let mut latest = std::collections::HashMap::new();
    let consumed = for_each_marked_line_from(path, from, "\"usage\"", |line| {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        let Some(record) = claude_record(&v) else {
            return;
        };
        // In every window that includes an earlier update, a later one for
        // the same message wins. Keep both if the timestamps went backwards.
        if let Some(id) = &record.id {
            let index = latest.entry(id.clone()).or_insert(out.len());
            if let Some(previous) = out.get_mut(*index)
                && previous.ts <= record.ts
            {
                *previous = record;
                return;
            }
            *index = out.len();
        }
        out.push(record);
    });
    (out, consumed)
}

/// Codex 세션 파일의 conversation id. session_meta의 payload.session_id가
/// 1순위 — 파일명 규칙(rollout-<ISO>-<uuid>.jsonl)은 codex 내부 구현이라
/// 폴백으로만 쓴다.
fn codex_conversation_id(content: &str, path: &Path) -> Option<String> {
    if let Some(id) = content.lines().take(4).find_map(session_meta_id) {
        return Some(id);
    }
    let stem = path.file_stem()?.to_str()?;
    let rest = stem.strip_prefix("rollout-")?;
    let parts: Vec<&str> = rest.split('-').collect();
    if parts.len() < 5 {
        return None;
    }
    let uuid = parts[parts.len() - 5..].join("-");
    (uuid.len() == 36).then_some(uuid)
}

fn session_meta_id(line: &str) -> Option<String> {
    if !line.contains("session_meta") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    value
        .pointer("/payload/session_id")?
        .as_str()
        .map(str::to_owned)
}

/// 파일 앞부분만 읽어 conversation id를 뽑는다. session_meta는 첫 몇 줄에
/// 있으므로 파일 전체를 문자열로 올릴 이유가 없다 — 수백 MB짜리 세션 로그가
/// 있어서 그 차이가 크다.
pub fn codex_conversation_id_of(path: &Path) -> Option<String> {
    let mut id = None;
    let mut left = 4;
    let _ = visit_metadata_lines(path, 0, |line, _| {
        left -= 1;
        let Some(line) = line else { return false };
        id = session_meta_id(line);
        id.is_none() && left > 0
    });
    id.or_else(|| codex_conversation_id("", path))
}

fn claude_record(v: &Value) -> Option<ClaudeRecord> {
    let ts = v.get("timestamp").and_then(|t| t.as_str()).unwrap_or("");
    if ts.is_empty() {
        return None;
    }
    let msg = v.get("message")?;
    let u = msg.get("usage")?;
    Some(ClaudeRecord {
        id: msg.get("id").and_then(|i| i.as_str()).map(String::from),
        input: u64_at(u, "input_tokens"),
        output: u64_at(u, "output_tokens"),
        cache_read: u64_at(u, "cache_read_input_tokens"),
        cache_write: u64_at(u, "cache_creation_input_tokens"),
        ts: ts.to_string(),
    })
}

pub fn codex_last(record: &Value) -> Option<(u64, u64, u64)> {
    record
        .pointer("/payload/info/last_token_usage")
        .map(codex_tokens)
}

fn codex_tokens(usage: &Value) -> (u64, u64, u64) {
    let input = u64_at(usage, "input_tokens");
    (
        input,
        u64_at(usage, "output_tokens"),
        u64_at(usage, "cached_input_tokens").min(input),
    )
}

pub fn scan_plan(path: &Path, now: FileStamp, cached: Option<(Resume, FileStamp)>) -> ResumePlan {
    let Some((resume, stamp)) = cached else {
        return ResumePlan::Full;
    };
    if stamp == now {
        return ResumePlan::Reuse;
    }
    resume_plan(cached, now, head_fingerprint(path, resume))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hebbian-usage-cache-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn stamp_changes_when_the_file_grows() {
        let dir = tmpdir("stamp");
        let f = dir.join("a.jsonl");
        fs::write(&f, "one\n").unwrap();
        let before = FileStamp::of(&f).unwrap();
        fs::write(&f, "one\ntwo\n").unwrap();
        let after = FileStamp::of(&f).unwrap();
        assert_ne!(
            before, after,
            "append-only 로그가 자라면 지문이 달라져야 한다"
        );
    }

    #[cfg(unix)]
    #[test]
    fn recent_logs_are_found_through_linked_folders() {
        let dir = tmpdir("linked");
        fs::create_dir_all(dir.join("elsewhere")).unwrap();
        fs::create_dir_all(dir.join("projects/real")).unwrap();
        fs::write(dir.join("elsewhere/linked.jsonl"), "x\n").unwrap();
        fs::write(dir.join("projects/real/own.jsonl"), "x\n").unwrap();
        fs::write(dir.join("projects/real/notes.txt"), "x\n").unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("projects/link")).unwrap();

        let mut found = Vec::new();
        recent_jsonl(&dir.join("projects"), UNIX_EPOCH, &mut found);
        found.sort();

        assert_eq!(
            found,
            vec![
                dir.join("projects/link/linked.jsonl"),
                dir.join("projects/real/own.jsonl"),
            ]
        );
    }

    #[test]
    fn repeated_claude_updates_keep_only_the_last_applicable_counts() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("stream.jsonl");
        let mut body = String::new();
        for i in 0..1000 {
            let id = i % 2;
            let record = json!({
                "timestamp":"now", "message":{"id":id.to_string(), "usage":{"input_tokens":i}}
            });
            body.push_str(&record.to_string());
            body.push('\n');
        }
        fs::write(&file, &body).unwrap();
        let (records, consumed) = parse_claude_records_from(&file, 0);
        assert_eq!(consumed, body.len() as u64);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].input, 998);
        assert_eq!(records[1].input, 999);
    }

    #[test]
    fn large_payloads_leave_usage_and_header_fields_in_a_bounded_record() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("session.jsonl");
        let large = "x".repeat(3 * 1024 * 1024);
        let line = format!(
            r#"{{"padding":"{large}","type":"session_meta","payload":{{"session_id":"real"}},"timestamp":"now","message":{{"usage":{{"input_tokens":7}}}}}}"#
        );
        fs::write(&file, format!("{line}\r\n{line}")).unwrap();
        let mut sizes = Vec::new();
        let end = for_each_marked_line_from(&file, 0, "\"usage\"", |line| sizes.push(line.len()));
        assert_eq!(end, line.len() as u64 + 2);
        assert_eq!(sizes.len(), 1);
        assert!(sizes[0] <= 1024 * 1024);
        assert_eq!(parse_claude_records_from(&file, 0).0[0].input, 7);
        assert_eq!(codex_conversation_id_of(&file).as_deref(), Some("real"));
    }

    #[test]
    fn a_scan_does_not_chase_writes_or_reopen_a_removed_log() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("session.jsonl");
        fs::write(&file, "first\nsecond\n").unwrap();
        let mut seen = Vec::new();
        let end = for_each_marked_line_from(&file, 0, "", |line| {
            seen.push(line.to_owned());
            if seen.len() == 1 {
                writeln!(
                    fs::OpenOptions::new().append(true).open(&file).unwrap(),
                    "third"
                )
                .unwrap();
            }
        });
        assert_eq!(seen, ["first", "second"]);
        let end = for_each_marked_line_from(&file, end, "", |line| {
            seen.push(line.to_owned());
            fs::remove_file(&file).unwrap();
        });
        assert_eq!(seen, ["first", "second", "third"]);
        assert_eq!(for_each_marked_line_from(&file, end, "", |_| panic!()), end);
    }

    #[test]
    fn offset_stops_at_the_last_complete_line() {
        let dir = tmpdir("offset");
        let f = dir.join("a.jsonl");
        // 마지막 줄은 쓰이는 중이라 개행이 없다.
        fs::write(&f, "{\"usage\":1}\n{\"usage\":2}\n{\"usage\":3").unwrap();

        let mut seen = Vec::new();
        let consumed = for_each_marked_line_from(&f, 0, "\"usage\"", |l| seen.push(l.to_string()));

        assert_eq!(seen, vec!["{\"usage\":1}", "{\"usage\":2}"]);
        assert_eq!(consumed, 24, "완결된 두 줄까지만 인정해야 한다");
        assert!(consumed < fs::metadata(&f).unwrap().len());
    }

    /// 잘려 있던 줄이 완성되면 그때 정확히 한 번 잡혀야 한다. 미완결 줄을
    /// 세면서 오프셋을 안 올리면 두 번 세고, 올리면 나머지를 잃는다.
    #[test]
    fn a_half_written_line_is_counted_exactly_once_when_it_completes() {
        let dir = tmpdir("halfline");
        let f = dir.join("a.jsonl");
        fs::write(&f, "{\"usage\":1}\n{\"usa").unwrap();

        let mut first = Vec::new();
        let after_first =
            for_each_marked_line_from(&f, 0, "\"usage\"", |l| first.push(l.to_string()));
        assert_eq!(first, vec!["{\"usage\":1}"]);

        // 기록기가 줄을 완성하고 하나 더 붙였다.
        fs::write(&f, "{\"usage\":1}\n{\"usage\":2}\n{\"usage\":3}\n").unwrap();
        let mut second = Vec::new();
        for_each_marked_line_from(&f, after_first, "\"usage\"", |l| second.push(l.to_string()));

        assert_eq!(second, vec!["{\"usage\":2}", "{\"usage\":3}"]);
        assert!(
            !second.contains(&"{\"usage\":1}".to_string()),
            "이미 센 줄을 또 세면 안 된다"
        );
    }

    #[test]
    fn resume_plan_reuses_only_an_identical_stamp() {
        let was = FileStamp {
            mtime: 10,
            size: 100,
        };
        let resume = Resume {
            parsed_bytes: 100,
            head: 7,
        };
        assert_eq!(resume_plan(Some((resume, was)), was, 7), ResumePlan::Reuse);
    }

    #[test]
    fn resume_plan_tails_an_append() {
        let was = FileStamp {
            mtime: 10,
            size: 100,
        };
        let now = FileStamp {
            mtime: 11,
            size: 180,
        };
        let resume = Resume {
            parsed_bytes: 100,
            head: 7,
        };
        assert_eq!(
            resume_plan(Some((resume, was)), now, 7),
            ResumePlan::Tail(100)
        );
    }

    /// 크기가 줄면 절단·회전이다. 꼬리만 읽으면 남은 앞부분을 또 세거나
    /// 엉뚱한 위치에서 이어 붙인다.
    #[test]
    fn resume_plan_restarts_after_truncation() {
        let was = FileStamp {
            mtime: 10,
            size: 100,
        };
        let now = FileStamp {
            mtime: 11,
            size: 40,
        };
        let resume = Resume {
            parsed_bytes: 100,
            head: 7,
        };
        assert_eq!(resume_plan(Some((resume, was)), now, 7), ResumePlan::Full);
    }

    /// 같은 이름에 다른 파일이 들어앉으면(크기는 더 커도) 앞부분이 달라진다.
    /// 이걸 못 잡으면 남의 파일 꼬리를 우리 레코드에 이어 붙인다.
    #[test]
    fn resume_plan_restarts_when_the_head_changed() {
        let was = FileStamp {
            mtime: 10,
            size: 100,
        };
        let now = FileStamp {
            mtime: 11,
            size: 400,
        };
        let resume = Resume {
            parsed_bytes: 100,
            head: 7,
        };
        assert_eq!(resume_plan(Some((resume, was)), now, 999), ResumePlan::Full);
    }

    #[test]
    fn head_fingerprint_is_stable_under_append_and_catches_a_rewrite() {
        let dir = tmpdir("head");
        let a = dir.join("a.jsonl");
        fs::write(&a, "first line\nrest\n").unwrap();
        let len = 16; // 이미 파싱한 구간 안의 고정 길이
        let before = head_fingerprint_of(&a, len);
        assert_ne!(before, 0);

        // append는 앞부분을 건드리지 않는다 — 4KB보다 작은 파일에서도.
        fs::write(&a, "first line\nrest\nmore\n").unwrap();
        assert_eq!(head_fingerprint_of(&a, len), before);

        // 앞을 갈아엎으면 달라져야 한다.
        fs::write(&a, "OTHER line\nrest\n").unwrap();
        assert_ne!(head_fingerprint_of(&a, len), before);

        // 요청 길이보다 짧아지면 0 — 호출자가 전체 재파싱으로 간다.
        fs::write(&a, "tiny").unwrap();
        assert_eq!(head_fingerprint_of(&a, len), 0);
    }

    #[test]
    fn marked_lines_are_streamed_and_bad_utf8_only_costs_its_line() {
        let dir = tmpdir("stream");
        let f = dir.join("a.jsonl");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"{\"usage\":1}\n");
        bytes.extend_from_slice(&[0xff, 0xfe, b'\n']); // 깨진 줄
        bytes.extend_from_slice(b"{\"usage\":2}\n");
        bytes.extend_from_slice(b"{\"other\":3}\n");
        fs::write(&f, bytes).unwrap();

        let mut seen = Vec::new();
        for_each_marked_line(&f, "\"usage\"", |l| seen.push(l.to_string()));

        assert_eq!(seen, vec!["{\"usage\":1}", "{\"usage\":2}"]);
    }
    fn rollout(dir: &Path, conversation: &str, lines: &[String]) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(format!("rollout-2026-07-29T02-02-09-{conversation}.jsonl"));
        let meta = json!({
            "timestamp": "2026-07-29T02:02:09.000Z",
            "type": "session_meta",
            "payload": {"session_id": conversation, "cwd": "/tmp"},
        })
        .to_string();
        let body = std::iter::once(meta)
            .chain(lines.iter().cloned())
            .collect::<Vec<_>>();
        // 실제 기록기와 같게 개행으로 끝낸다.
        std::fs::write(&path, format!("{}\n", body.join("\n"))).unwrap();
        path
    }
    #[test]
    fn codex_conversation_id_prefers_session_meta_over_file_name() {
        let temp = tempfile::tempdir().unwrap();
        let path = rollout(temp.path(), "019fa9ad-38dd-7263-9554-7faf5ca228c1", &[]);
        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            codex_conversation_id(&content, &path).as_deref(),
            Some("019fa9ad-38dd-7263-9554-7faf5ca228c1"),
        );
    }

    #[test]
    fn codex_conversation_id_falls_back_to_rollout_file_name() {
        let path =
            Path::new("/x/rollout-2026-07-29T02-02-09-019fa9ad-38dd-7263-9554-7faf5ca228c1.jsonl");
        assert_eq!(
            codex_conversation_id("{}\n", path).as_deref(),
            Some("019fa9ad-38dd-7263-9554-7faf5ca228c1"),
        );
    }

    #[test]
    fn a_growing_log_is_read_up_to_its_original_stamp() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("growing.jsonl");
        fs::write(&file, "one\ntwo\n").unwrap();
        let size = FileStamp::of(&file).unwrap().size;
        let mut seen = Vec::new();
        let end = read_lines(&file, 0, size, 512, &mut None, |line| {
            seen.push(line.unwrap().to_owned());
            if seen.len() == 1 {
                fs::OpenOptions::new()
                    .append(true)
                    .open(&file)
                    .unwrap()
                    .write_all(b"three\n")
                    .unwrap();
            }
            true
        })
        .unwrap();
        assert_eq!(seen, ["one", "two"]);
        assert_eq!(end, size);
        for_each_marked_line_from(&file, end, "", |line| seen.push(line.into()));
        assert_eq!(seen, ["one", "two", "three"]);
    }
}
