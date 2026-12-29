//! Find a safe lower bound in chronological JSONL. Probe only complete
//! records and never advance past an unverified timestamp.
use super::{
    Budget, CallCache, FileStamp, Input, Log, MAX_CACHED_FILES, MAX_LINE, codex_conversation_id,
    read_lines,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

const BLOCK: u64 = 128 * 1024;

#[derive(Deserialize)]
struct Stamp<'a> {
    timestamp: &'a str,
}

fn lower_bound(path: &Path, size: u64, from: i64, deadline: Instant) -> io::Result<u64> {
    if size <= BLOCK {
        return Ok(0);
    }
    let mut file = BufReader::new(File::open(path)?);
    let mut line = Vec::new();
    let (mut low, mut high) = (0, size);
    while high.saturating_sub(low) > BLOCK && Instant::now() < deadline {
        let mid = low + (high - low) / 2;
        file.seek(SeekFrom::Start(mid))?;
        let mut probe = file.by_ref().take((size - mid).min(MAX_LINE));
        // The probe can begin in the middle of a multibyte character.
        let mut end = mid + probe.skip_until(b'\n')? as u64;
        let mut found = false;
        while Instant::now() < deadline {
            line.clear();
            end += probe.read_until(b'\n', &mut line)? as u64;
            if !line.ends_with(b"\n") {
                break;
            }
            let Some(at) = serde_json::from_slice::<Stamp>(&line)
                .ok()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.timestamp).ok())
            else {
                continue;
            };
            if at.timestamp_millis() < from {
                low = end;
            } else {
                high = mid;
            }
            found = true;
            break;
        }
        if !found {
            // No usable date in this probe. Stream from the last proven
            // lower bound, including any undated or partial trailing lines.
            break;
        }
    }
    Ok(low)
}

impl Log {
    fn read_header(&mut self, path: &Path, size: u64, from: i64) -> io::Result<()> {
        // SessionMeta at the head owns the thread and fork identity.
        read_lines(path, 0, size, MAX_LINE, &mut None, |line| {
            if let Some(line) = line.filter(|l| l.contains("session_meta")) {
                self.read("codex", line, from, &mut Default::default(), usize::MAX);
            }
            false
        })?;
        Ok(())
    }

    pub(super) fn seek_window(
        &mut self,
        path: &Path,
        size: u64,
        from: i64,
        codex: bool,
        deadline: Instant,
    ) -> io::Result<()> {
        let start = lower_bound(path, size, from, deadline)?;
        if start > 0 {
            self.discarded = Some(from.saturating_sub(1));
            self.resume.parsed_bytes = start;
            if codex {
                self.read_header(path, size, from)?;
                self.before = start;
            }
        }
        Ok(())
    }

    // A Codex call can be separated from the next one by many non-usage
    // records. Walk back in blocks until one total is known. Only a byte
    // offset survives a deadline in the middle of this search.
    pub(super) fn previous_total(
        &mut self,
        path: &Path,
        from: i64,
        deadline: Instant,
    ) -> io::Result<()> {
        let mut file = File::open(path)?;
        let mut buf = Vec::new();
        let mut block = BLOCK;
        while self.before > 0 && Instant::now() < deadline {
            let start = self.before.saturating_sub(block);
            file.seek(SeekFrom::Start(start))?;
            buf.resize((self.before - start) as usize, 0);
            file.read_exact(&mut buf)?;
            // Include complete lines only. If the first one is split, read
            // it again in the preceding block with its missing prefix.
            let skip = if start == 0 {
                0
            } else {
                match buf.iter().position(|b| *b == b'\n') {
                    Some(i) if i + 1 < buf.len() => i + 1,
                    _ if block < MAX_LINE => {
                        block *= 2;
                        continue;
                    }
                    _ => {
                        self.before = start;
                        continue;
                    }
                }
            };
            self.before = start + skip as u64;
            // The last record of an archived rollout may be half written.
            for bytes in buf[skip..].rsplit(|b| *b == b'\n').skip(1) {
                if let Ok(line) = std::str::from_utf8(bytes)
                    && line.contains("token_count")
                {
                    self.read("codex", line, from, &mut Default::default(), usize::MAX);
                    if self.baseline.is_some() {
                        self.before = 0;
                        return Ok(());
                    }
                }
            }
            block = BLOCK;
        }
        Ok(())
    }
}

// Only open an older rollout when a current fork names it. Its last
// total is a baseline, never a call in the requested interval.
impl CallCache {
    pub(super) fn parent_totals(
        &mut self,
        logs: &mut HashMap<PathBuf, Log>,
        inputs: &mut Vec<Input>,
        older: Vec<(PathBuf, FileStamp)>,
        budget: &mut Budget,
    ) {
        let mut parents: HashSet<_> = logs
            .values()
            .filter(|l| !l.referenced)
            .filter_map(|l| l.parent.clone())
            .collect();
        for thread in logs.values().filter_map(|l| l.thread.as_ref()) {
            parents.remove(thread);
        }
        for (path, stamp) in older {
            if parents.is_empty() || logs.len() >= MAX_CACHED_FILES {
                break;
            }
            // A rollout name is a cheap rejection filter. SessionMeta.id
            // remains authoritative, including for renamed files.
            if codex_conversation_id("", &path).is_some_and(|id| !parents.contains(&id)) {
                continue;
            }
            if Instant::now() >= budget.deadline {
                budget.complete = false;
                budget.resumable = true;
                break;
            }
            let mut log = self
                .files
                .remove(&path)
                .filter(|l| l.stamp == stamp && l.discarded == Some(i64::MAX))
                .unwrap_or_else(|| Log {
                    stamp,
                    before: stamp.size,
                    discarded: Some(i64::MAX),
                    ..Log::default()
                });
            if log.before > 0 {
                if log.thread.is_none() && log.read_header(&path, stamp.size, i64::MAX).is_err() {
                    continue;
                }
                if !log.thread.as_ref().is_some_and(|id| parents.contains(id)) {
                    // Reuse the header when a continuation must search
                    // several blocks or nonstandard rollout names.
                    logs.insert(path, log);
                    continue;
                }
                if log
                    .previous_total(&path, i64::MAX, budget.deadline)
                    .is_err()
                {
                    continue;
                }
                if log.before > 0 {
                    budget.complete = false;
                    budget.resumable = true;
                }
            }
            if let Some(id) = &log.thread {
                parents.remove(id);
            }
            inputs.push(("codex", path.clone(), stamp, None));
            logs.insert(path, log);
        }
    }
}
