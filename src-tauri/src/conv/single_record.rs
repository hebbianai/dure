//! Exact one-conversation record reads, local and over SSH.
//!
//! Opening an agent's details card used to list every provider conversation on
//! the machine (or walk every remote SSH directory) just to find one record.
//! Claude and Codex conversations have exact provider-native file locations, so
//! these readers locate only that conversation's own transcript and parse it
//! through the shared [`TranscriptCache`]. Providers without exact file lookup
//! fall back to their own existing listing collector.

use super::{
    claude_subagent_count, collect_gemini, collect_grok, collect_opencode_database,
    collect_opencode_json, finalize, find_claude_conversation, find_remote_claude_conversation,
    local_location, mtime, opencode_database_paths, pi_sessions, place_local_records,
    remote_claude_subagent_files, safe_id, transcript_cache, transcript_facts, transcript_name,
    DiscoveryRoots, ProviderConversationRecord, RemoteClaudeConversation, RemoteLocations,
    TranscriptCache, TranscriptOutcome, MAX_PROVIDER_DIRECTORIES, MAX_TRANSCRIPT_DISCOVERY_ENTRIES,
};
use crate::ssh::files::Files;
use dure_provider_profile::transcript::modified_at;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    Row,
};
use std::{
    cmp::Reverse,
    fs,
    path::{Component, Path, PathBuf},
    time::Duration,
};

const MAX_REMOTE_LOCATE_CANDIDATES: usize = 16;
const REMOTE_LOCATE_DONE: &str = "DONE";

#[derive(Default)]
struct CodexStateLookup {
    rollout_path: Option<PathBuf>,
    subagent_count: usize,
}

fn has_parent_dir(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn codex_allowed_rollout_roots(sessions_root: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut roots = Vec::new();
    if let Ok(canonical) = fs::canonicalize(sessions_root) {
        if canonical.is_dir() {
            roots.push((canonical, sessions_root.to_path_buf()));
        }
    }
    if let Some(archived_logical) = sessions_root
        .parent()
        .map(|parent| parent.join("archived_sessions"))
    {
        if let Ok(canonical) = fs::canonicalize(&archived_logical) {
            if canonical.is_dir() {
                roots.push((canonical, archived_logical));
            }
        }
    }
    roots
}

/// Validates a `rollout_path` from Codex's SQLite state database against the
/// active and archived rollout roots, rebasing onto the logical root so the
/// resulting path shares the exact cache key used by full listings.
fn validate_local_codex_rollout_path(sessions_root: &Path, rollout_path: &str) -> Option<PathBuf> {
    let canonical = fs::canonicalize(rollout_path)
        .ok()
        .filter(|path| path.is_file())?;
    for (canonical_root, logical_root) in codex_allowed_rollout_roots(sessions_root) {
        if let Ok(relative) = canonical.strip_prefix(&canonical_root) {
            return Some(logical_root.join(relative));
        }
    }
    None
}

async fn codex_state_lookup(
    sessions_root: &Path,
    state_database: &Path,
    conversation_id: &str,
) -> CodexStateLookup {
    if !state_database.is_file() {
        return CodexStateLookup::default();
    }
    let options = SqliteConnectOptions::new()
        .filename(state_database)
        .read_only(true)
        .create_if_missing(false)
        .busy_timeout(Duration::from_millis(100));
    let Ok(pool) = SqlitePoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_millis(250))
        .connect_with(options)
        .await
    else {
        return CodexStateLookup::default();
    };
    let raw_rollout_path =
        sqlx::query_scalar::<_, String>("SELECT rollout_path FROM threads WHERE id = ? LIMIT 1")
            .bind(conversation_id)
            .fetch_optional(&pool)
            .await
            .ok()
            .flatten();
    let subagent_count = sqlx::query(
        "SELECT COUNT(DISTINCT child_thread_id) AS count \
         FROM thread_spawn_edges WHERE parent_thread_id = ?",
    )
    .bind(conversation_id)
    .fetch_optional(&pool)
    .await
    .ok()
    .flatten()
    .and_then(|row| row.try_get::<i64, _>("count").ok())
    .and_then(|count| usize::try_from(count).ok())
    .unwrap_or(0);
    pool.close().await;
    let rollout_path = raw_rollout_path
        .as_deref()
        .and_then(|path| validate_local_codex_rollout_path(sessions_root, path));
    CodexStateLookup {
        rollout_path,
        subagent_count,
    }
}

/// Finds local Codex rollout candidates whose filename ends with
/// `{conversation_id}.jsonl` (plain or `.jsonl.zst`), without opening any file.
fn find_codex_candidate_files(
    directory: &Path,
    suffix: &str,
    depth: usize,
    inspected: &mut usize,
    output: &mut Vec<(Duration, PathBuf)>,
) {
    if depth > 4 || *inspected >= MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries
        .flatten()
        .take(MAX_TRANSCRIPT_DISCOVERY_ENTRIES.saturating_sub(*inspected))
    {
        if *inspected >= MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
            return;
        }
        *inspected += 1;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            find_codex_candidate_files(&path, suffix, depth + 1, inspected, output);
        } else if kind.is_file()
            && transcript_name(&path).is_some_and(|name| name.ends_with(suffix))
        {
            output.push((modified_at(&path), path));
        }
    }
}

fn local_claude_record_with_cache(
    root: &Path,
    conversation_id: &str,
    cache: &TranscriptCache,
) -> Option<ProviderConversationRecord> {
    let (project, path) = find_claude_conversation(root, conversation_id)?;
    let TranscriptOutcome::Conversation(facts) =
        transcript_facts::local_claude(cache, &path, conversation_id)?
    else {
        return None;
    };
    let mut candidate = facts.local_candidate(mtime(&path))?;
    candidate.record.subagent_count = claude_subagent_count(&project, conversation_id);
    let mut record = candidate.record;
    place_local_records(std::slice::from_mut(&mut record), local_location);
    Some(record)
}

fn local_codex_record_from_path(
    sessions_root: &Path,
    path: &Path,
    conversation_id: &str,
    subagent_count: usize,
    cache: &TranscriptCache,
) -> Option<ProviderConversationRecord> {
    let TranscriptOutcome::Conversation(facts) = transcript_facts::local_codex(cache, path)? else {
        return None;
    };
    if facts.id() != conversation_id {
        return None;
    }
    let mut candidate = facts.local_candidate(mtime(path))?;
    candidate.record.subagent_count = subagent_count;
    if let Some(provider_root) = sessions_root.parent() {
        let provider_titles = super::super::codex_thread_index::titles(provider_root);
        if let Some(title) = provider_titles.get(conversation_id) {
            candidate.record.title = title.clone();
        }
    }
    let mut record = candidate.record;
    place_local_records(std::slice::from_mut(&mut record), local_location);
    Some(record)
}

fn local_codex_record_from_state(
    sessions_root: &Path,
    conversation_id: &str,
    state: CodexStateLookup,
    cache: &TranscriptCache,
) -> Option<ProviderConversationRecord> {
    if let Some(path) = state.rollout_path.as_deref() {
        if let Some(record) = local_codex_record_from_path(
            sessions_root,
            path,
            conversation_id,
            state.subagent_count,
            cache,
        ) {
            return Some(record);
        }
    }
    let suffix = format!("{conversation_id}.jsonl");
    let mut candidates = Vec::new();
    let mut inspected = 0;
    find_codex_candidate_files(sessions_root, &suffix, 0, &mut inspected, &mut candidates);
    if let Some(archived) = sessions_root
        .parent()
        .map(|parent| parent.join("archived_sessions"))
    {
        find_codex_candidate_files(&archived, &suffix, 0, &mut inspected, &mut candidates);
    }
    candidates.sort_by_key(|(modified, _)| Reverse(*modified));
    for (_, path) in candidates {
        if let Some(record) = local_codex_record_from_path(
            sessions_root,
            &path,
            conversation_id,
            state.subagent_count,
            cache,
        ) {
            return Some(record);
        }
    }
    None
}

async fn local_codex_record_with_cache(
    sessions_root: &Path,
    state_database: &Path,
    conversation_id: &str,
    cache: &TranscriptCache,
) -> Option<ProviderConversationRecord> {
    let state = codex_state_lookup(sessions_root, state_database, conversation_id).await;
    local_codex_record_from_state(sessions_root, conversation_id, state, cache)
}

async fn record_for_roots_with_cache(
    roots: &DiscoveryRoots,
    provider: &str,
    conversation_id: &str,
    cache: &TranscriptCache,
) -> Result<Option<ProviderConversationRecord>, String> {
    if !safe_id(conversation_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    match provider {
        "claude" => Ok(local_claude_record_with_cache(
            &roots.transcripts.claude_projects,
            conversation_id,
            cache,
        )),
        "codex" => Ok(local_codex_record_with_cache(
            &roots.transcripts.codex_sessions,
            &roots.codex_state_database,
            conversation_id,
            cache,
        )
        .await),
        "gemini" => {
            let mut candidates = Vec::new();
            collect_gemini(&roots.gemini, &mut candidates);
            Ok(finalize(candidates)
                .into_iter()
                .find(|record| record.id == conversation_id))
        }
        "pi" => {
            let mut candidates = Vec::new();
            pi_sessions::collect(&roots.transcripts.pi_sessions, &mut candidates);
            Ok(finalize(candidates)
                .into_iter()
                .find(|record| record.id == conversation_id))
        }
        "grok" => {
            let mut candidates = Vec::new();
            collect_grok(&roots.grok, &mut candidates);
            Ok(finalize(candidates)
                .into_iter()
                .find(|record| record.id == conversation_id))
        }
        "opencode" => {
            let mut candidates = Vec::new();
            collect_opencode_json(&roots.opencode_data, &mut candidates);
            for database in opencode_database_paths(roots) {
                collect_opencode_database(&database, &mut candidates).await;
            }
            Ok(finalize(candidates)
                .into_iter()
                .find(|record| record.id == conversation_id))
        }
        _ => Ok(None),
    }
}

/// Read one local provider-owned conversation record without walking unrelated
/// transcripts when the provider supports exact lookup (Claude and Codex).
pub async fn record_global(
    provider: &str,
    conversation_id: &str,
) -> Result<Option<ProviderConversationRecord>, String> {
    if !safe_id(conversation_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    let roots = DiscoveryRoots::from_environment();
    match provider {
        "claude" | "gemini" | "pi" | "grok" => {
            let provider = provider.to_string();
            let conversation_id = conversation_id.to_string();
            tauri::async_runtime::spawn_blocking(move || match provider.as_str() {
                "claude" => Ok(local_claude_record_with_cache(
                    &roots.transcripts.claude_projects,
                    &conversation_id,
                    transcript_cache(),
                )),
                "gemini" => {
                    let mut candidates = Vec::new();
                    collect_gemini(&roots.gemini, &mut candidates);
                    Ok(finalize(candidates)
                        .into_iter()
                        .find(|record| record.id == conversation_id))
                }
                "pi" => {
                    let mut candidates = Vec::new();
                    pi_sessions::collect(&roots.transcripts.pi_sessions, &mut candidates);
                    Ok(finalize(candidates)
                        .into_iter()
                        .find(|record| record.id == conversation_id))
                }
                "grok" => {
                    let mut candidates = Vec::new();
                    collect_grok(&roots.grok, &mut candidates);
                    Ok(finalize(candidates)
                        .into_iter()
                        .find(|record| record.id == conversation_id))
                }
                _ => Ok(None),
            })
            .await
            .map_err(|error| format!("provider conversation record task failed: {error}"))?
        }
        "codex" => {
            let state = codex_state_lookup(
                &roots.transcripts.codex_sessions,
                &roots.codex_state_database,
                conversation_id,
            )
            .await;
            let sessions_root = roots.transcripts.codex_sessions;
            let conversation_id = conversation_id.to_string();
            tauri::async_runtime::spawn_blocking(move || {
                local_codex_record_from_state(
                    &sessions_root,
                    &conversation_id,
                    state,
                    transcript_cache(),
                )
            })
            .await
            .map_err(|error| format!("Codex conversation record task failed: {error}"))
        }
        _ => {
            record_for_roots_with_cache(&roots, provider, conversation_id, transcript_cache()).await
        }
    }
}

fn remote_claude_locate_script(root: &Path, conversation_id: &str) -> String {
    format!(
        r#"root={root}
id={id}
[ -d "$root" ] || {{ printf '{done}\n'; exit 0; }}
count=0
for d in "$root"/*; do
  [ -d "$d" ] || continue
  f="$d/$id.jsonl"
  if [ -f "$f" ]; then
    printf 'path=%s\n' "$f"
    count=$((count + 1))
    [ "$count" -ge {limit} ] && break
  fi
done
printf '{done}\n'
"#,
        root = crate::shell_words::quote(&root.to_string_lossy()),
        id = crate::shell_words::quote(conversation_id),
        limit = MAX_REMOTE_LOCATE_CANDIDATES,
        done = REMOTE_LOCATE_DONE,
    )
}

fn parse_remote_claude_locate_output(
    root: &Path,
    conversation_id: &str,
    stdout: &str,
) -> Option<Vec<PathBuf>> {
    let expected_name = format!("{conversation_id}.jsonl");
    let mut done = false;
    let mut paths = Vec::new();
    for line in stdout.lines() {
        if line == REMOTE_LOCATE_DONE {
            done = true;
            break;
        }
        let Some(raw) = line.strip_prefix("path=") else {
            continue;
        };
        let path = PathBuf::from(raw);
        if has_parent_dir(&path)
            || !path.starts_with(root)
            || path.file_name().and_then(|value| value.to_str()) != Some(expected_name.as_str())
            || path.parent().and_then(Path::parent) != Some(root)
        {
            continue;
        }
        if paths.len() < MAX_REMOTE_LOCATE_CANDIDATES {
            paths.push(path);
        }
    }
    done.then_some(paths)
}

fn locate_remote_claude_conversation(
    sftp: &Files,
    opts: &crate::ssh::SshOptions,
    root: &Path,
    conversation_id: &str,
) -> Option<RemoteClaudeConversation> {
    let command = format!(
        "sh -c {}",
        crate::shell_words::quote(&remote_claude_locate_script(root, conversation_id))
    );
    if let Ok(result) = crate::ssh::exec_once(opts, &command) {
        if result.code == 0 {
            if let Some(paths) =
                parse_remote_claude_locate_output(root, conversation_id, &result.stdout)
            {
                return paths
                    .into_iter()
                    .filter_map(|path| {
                        let project = path.parent()?.to_path_buf();
                        let metadata = sftp.stat(&path).ok()?;
                        if !metadata.is_file() {
                            return None;
                        }
                        Some(RemoteClaudeConversation {
                            project,
                            path,
                            modified: metadata.mtime.unwrap_or(0),
                            size: metadata.size?,
                        })
                    })
                    .max_by_key(|conversation| conversation.modified);
            }
        }
    }
    find_remote_claude_conversation(sftp, root, conversation_id)
}

const REMOTE_CODEX_SQLITE_SCRIPT: &str = r##"import os,sqlite3,sys,urllib.parse
sessions,archived,cid=sys.argv[1],sys.argv[2],sys.argv[3]
real_sessions=os.path.realpath(sessions) if os.path.isdir(sessions) else None
real_archived=os.path.realpath(archived) if os.path.isdir(archived) else None
provider_root=os.path.dirname(real_sessions) if real_sessions else os.path.dirname(sessions)
db=os.path.join(provider_root,"state_5.sqlite")
if not os.path.isfile(db): sys.exit(0)
conn=sqlite3.connect("file:"+urllib.parse.quote(db,safe="/")+"?mode=ro",uri=True,timeout=0.1)
try:
  try:
    row=conn.execute("SELECT COUNT(DISTINCT child_thread_id) FROM thread_spawn_edges WHERE parent_thread_id = ?",(cid,)).fetchone()
    if row and isinstance(row[0],int) and row[0]>0:
      print("subagents=%d"%row[0])
  except Exception:
    pass
  row=conn.execute("SELECT rollout_path FROM threads WHERE id = ? LIMIT 1",(cid,)).fetchone()
  if row and isinstance(row[0],str) and os.path.isfile(row[0]):
    real=os.path.realpath(row[0])
    for real_root,logical_root in ((real_sessions,sessions),(real_archived,archived)):
      if real_root and real.startswith(real_root+os.sep):
        print("path="+os.path.join(logical_root,os.path.relpath(real,real_root)))
        break
finally:
  conn.close()
"##;

fn remote_codex_locate_script(sessions: &Path, archived: &Path, conversation_id: &str) -> String {
    format!(
        r#"sessions={sessions}
archived={archived}
id={id}
found=0
if command -v python3 >/dev/null 2>&1; then
  out=$(python3 -c {python} "$sessions" "$archived" "$id" 2>/dev/null) || out=
  if [ -n "$out" ]; then
    printf '%s\n' "$out"
    case "$out" in *path=*) found=1 ;; esac
  fi
fi
if [ "$found" -eq 0 ]; then
  count=0
  for base in "$sessions" "$archived"; do
    [ -d "$base" ] || continue
    real=$(cd -- "$base" 2>/dev/null && pwd -P) || continue
    listed=$(find "$real" -maxdepth 5 -type f -name "*$id.jsonl" 2>/dev/null) || exit 1
    [ -n "$listed" ] || continue
    while IFS= read -r f; do
      [ -n "$f" ] || continue
      rel=${{f#"$real"/}}
      [ "$rel" != "$f" ] || continue
      printf 'path=%s/%s\n' "$base" "$rel"
      count=$((count + 1))
      [ "$count" -ge {limit} ] && break
    done <<EOF
$listed
EOF
    [ "$count" -ge {limit} ] && break
  done
fi
printf '{done}\n'
"#,
        sessions = crate::shell_words::quote(&sessions.to_string_lossy()),
        archived = crate::shell_words::quote(&archived.to_string_lossy()),
        id = crate::shell_words::quote(conversation_id),
        python = crate::shell_words::quote(REMOTE_CODEX_SQLITE_SCRIPT),
        limit = MAX_REMOTE_LOCATE_CANDIDATES,
        done = REMOTE_LOCATE_DONE,
    )
}

struct RemoteCodexLocated {
    paths: Vec<PathBuf>,
    subagent_count: usize,
}

fn parse_remote_codex_locate_output(
    sessions: &Path,
    archived: &Path,
    stdout: &str,
) -> Option<RemoteCodexLocated> {
    let mut done = false;
    let mut paths = Vec::new();
    let mut subagent_count = 0;
    for line in stdout.lines() {
        if line == REMOTE_LOCATE_DONE {
            done = true;
            break;
        }
        if let Some(value) = line.strip_prefix("subagents=") {
            if let Ok(count) = value.trim().parse::<usize>() {
                subagent_count = count;
            }
            continue;
        }
        let Some(raw) = line.strip_prefix("path=") else {
            continue;
        };
        let path = PathBuf::from(raw);
        if has_parent_dir(&path)
            || (!path.starts_with(sessions) && !path.starts_with(archived))
            || path.extension().and_then(|value| value.to_str()) != Some("jsonl")
        {
            continue;
        }
        if paths.len() < MAX_REMOTE_LOCATE_CANDIDATES {
            paths.push(path);
        }
    }
    done.then_some(RemoteCodexLocated {
        paths,
        subagent_count,
    })
}

struct RemoteCodexCandidate {
    path: PathBuf,
    size: u64,
    modified: u64,
}

/// Pure-SFTP fallback when remote command execution is unavailable: matches
/// only filenames ending with `{conversation_id}.jsonl` and never opens
/// unrelated transcripts.
fn find_remote_codex_candidates_sftp(
    sftp: &Files,
    directory: &Path,
    suffix: &str,
    depth: usize,
    inspected: &mut usize,
    output: &mut Vec<RemoteCodexCandidate>,
) {
    if depth > 4 || *inspected >= MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
        return;
    }
    let Ok(entries) = sftp.readdir(directory) else {
        return;
    };
    for (path, metadata) in entries.into_iter().take(MAX_PROVIDER_DIRECTORIES) {
        if *inspected >= MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
            return;
        }
        *inspected += 1;
        if metadata.is_dir() {
            find_remote_codex_candidates_sftp(sftp, &path, suffix, depth + 1, inspected, output);
            continue;
        }
        let Some(size) = metadata.size else {
            continue;
        };
        if metadata.is_file()
            && path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.ends_with(suffix))
        {
            output.push(RemoteCodexCandidate {
                path,
                size,
                modified: metadata.mtime.unwrap_or(0),
            });
        }
    }
}

fn locate_remote_codex_candidates(
    sftp: &Files,
    opts: &crate::ssh::SshOptions,
    sessions: &Path,
    archived: &Path,
    conversation_id: &str,
) -> (Vec<RemoteCodexCandidate>, usize) {
    let command = format!(
        "sh -c {}",
        crate::shell_words::quote(&remote_codex_locate_script(
            sessions,
            archived,
            conversation_id,
        ))
    );
    if let Ok(result) = crate::ssh::exec_once(opts, &command) {
        if result.code == 0 {
            if let Some(located) =
                parse_remote_codex_locate_output(sessions, archived, &result.stdout)
            {
                let mut candidates = located
                    .paths
                    .into_iter()
                    .filter_map(|path| {
                        let metadata = sftp.stat(&path).ok()?;
                        if !metadata.is_file() {
                            return None;
                        }
                        Some(RemoteCodexCandidate {
                            path,
                            size: metadata.size?,
                            modified: metadata.mtime.unwrap_or(0),
                        })
                    })
                    .collect::<Vec<_>>();
                candidates.sort_by_key(|candidate| Reverse(candidate.modified));
                return (candidates, located.subagent_count);
            }
        }
    }
    let suffix = format!("{conversation_id}.jsonl");
    let mut candidates = Vec::new();
    let mut inspected = 0;
    find_remote_codex_candidates_sftp(sftp, sessions, &suffix, 0, &mut inspected, &mut candidates);
    find_remote_codex_candidates_sftp(sftp, archived, &suffix, 0, &mut inspected, &mut candidates);
    candidates.sort_by_key(|candidate| Reverse(candidate.modified));
    (candidates, 0)
}

fn remote_claude_record_with_cache(
    sftp: &Files,
    opts: &crate::ssh::SshOptions,
    root: &Path,
    host_id: &str,
    conversation_id: &str,
    cache: &TranscriptCache,
) -> Option<ProviderConversationRecord> {
    let found = locate_remote_claude_conversation(sftp, opts, root, conversation_id)?;
    let TranscriptOutcome::Conversation(facts) = transcript_facts::remote(
        cache,
        sftp,
        host_id,
        &found.path,
        (found.size, found.modified),
        |windows| TranscriptOutcome::claude(conversation_id, windows),
    )?
    else {
        return None;
    };
    let mut locations = RemoteLocations::new(opts);
    let mut candidate = facts.remote_candidate(&mut locations, host_id, found.modified)?;
    candidate.record.subagent_count =
        remote_claude_subagent_files(sftp, &found.project, conversation_id).len();
    Some(candidate.record)
}

fn remote_codex_record_with_cache(
    sftp: &Files,
    opts: &crate::ssh::SshOptions,
    sessions: &Path,
    archived: &Path,
    host_id: &str,
    conversation_id: &str,
    cache: &TranscriptCache,
) -> Option<ProviderConversationRecord> {
    let (candidates, subagent_count) =
        locate_remote_codex_candidates(sftp, opts, sessions, archived, conversation_id);
    for found in candidates {
        let Some(TranscriptOutcome::Conversation(facts)) = transcript_facts::remote(
            cache,
            sftp,
            host_id,
            &found.path,
            (found.size, found.modified),
            TranscriptOutcome::codex,
        ) else {
            continue;
        };
        if facts.id() != conversation_id {
            continue;
        }
        let mut locations = RemoteLocations::new(opts);
        let mut candidate = facts.remote_candidate(&mut locations, host_id, found.modified)?;
        candidate.record.subagent_count = subagent_count;
        return Some(candidate.record);
    }
    None
}

fn record_remote_on_sftp(
    sftp: &Files,
    opts: &crate::ssh::SshOptions,
    home: &Path,
    host_id: &str,
    provider: &str,
    conversation_id: &str,
    cache: &TranscriptCache,
) -> Result<Option<ProviderConversationRecord>, String> {
    if !safe_id(host_id) {
        return Err("remote provider history host id is invalid".to_string());
    }
    if !safe_id(conversation_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    match provider {
        "claude" => Ok(remote_claude_record_with_cache(
            sftp,
            opts,
            &home.join(".claude/projects"),
            host_id,
            conversation_id,
            cache,
        )),
        "codex" => Ok(remote_codex_record_with_cache(
            sftp,
            opts,
            &home.join(".codex/sessions"),
            &home.join(".codex/archived_sessions"),
            host_id,
            conversation_id,
            cache,
        )),
        _ => Ok(None),
    }
}

/// Read one provider-owned conversation record from one registered SSH host
/// without walking every remote directory or parsing unrelated transcripts.
pub fn record_remote(
    host_id: &str,
    opts: &crate::ssh::SshOptions,
    provider: &str,
    conversation_id: &str,
) -> Result<Option<ProviderConversationRecord>, String> {
    if !safe_id(host_id) {
        return Err("remote provider history host id is invalid".to_string());
    }
    if !safe_id(conversation_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    let sftp = Files::of(opts)?;
    let home = sftp
        .realpath(Path::new("."))
        .map_err(|error| format!("resolve remote home: {error}"))?;
    sftp.find(|sftp| {
        record_remote_on_sftp(
            sftp,
            opts,
            &home,
            host_id,
            provider,
            conversation_id,
            transcript_cache(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conv::recent_sessions::discover;
    use dure_provider_profile::transcript::TranscriptRoots;
    use sqlx::{Connection, SqliteConnection};
    use std::time::{Instant, UNIX_EPOCH};

    fn test_roots(temporary: &tempfile::TempDir) -> DiscoveryRoots {
        DiscoveryRoots {
            transcripts: TranscriptRoots::resolve(temporary.path(), |_| None),
            codex_state_database: temporary.path().join(".codex/state_5.sqlite"),
            gemini: temporary.path().join(".gemini"),
            grok: temporary.path().join(".grok"),
            opencode_data: temporary.path().join(".local/share/opencode"),
            opencode_db_override: None,
        }
    }

    fn write_claude_transcript(path: &Path, cwd: &Path, prompts: &[&str]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A listing keeps only the newest of the transcripts that share a first
        // message's id, as a resumed conversation's do.
        let conversation = path.file_stem().unwrap().to_str().unwrap();
        let content = prompts
            .iter()
            .enumerate()
            .map(|(index, prompt)| {
                serde_json::json!({
                    "type": "user",
                    "uuid": format!("{conversation}-message-{index}"),
                    "cwd": cwd,
                    "gitBranch": "feat/exact-read",
                    "message": {"content": prompt}
                })
                .to_string()
            })
            .chain(std::iter::once(
                serde_json::json!({
                    "type": "assistant",
                    "message": {
                        "model": "claude-sonnet-4-5",
                        "effort": "high",
                        "content": [{"type": "text", "text": "Done"}]
                    }
                })
                .to_string(),
            ))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(path, content).unwrap();
    }

    fn write_codex_rollout(path: &Path, id: &str, cwd: &Path, prompt: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = [
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": id,
                    "cwd": cwd,
                    "originator": "codex-tui",
                    "git": {"branch": "main"}
                }
            }),
            serde_json::json!({
                "type": "turn_context",
                "payload": {"model": "gpt-5.3-codex", "effort": "medium"}
            }),
            serde_json::json!({
                "type": "event_msg",
                "payload": {"type": "user_message", "message": prompt}
            }),
            serde_json::json!({
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "Handled"}]
                }
            }),
        ]
        .into_iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        fs::write(path, content).unwrap();
    }

    fn rewrite_keeping_modified(path: &Path, content: &str) {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        fs::write(path, content).unwrap();
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(modified).unwrap();
    }

    #[test]
    fn exact_claude_record_matches_full_listing_without_reading_unrelated_transcripts() {
        tauri::async_runtime::block_on(async {
            let temporary = tempfile::tempdir().unwrap();
            let roots = test_roots(&temporary);
            let cwd = temporary.path().join("workspace");
            fs::create_dir_all(cwd.join(".git")).unwrap();
            fs::write(
                cwd.join(".git/config"),
                "[remote \"origin\"]\n\turl = git@github.com:acme/dure.git\n",
            )
            .unwrap();

            let target_path = roots
                .transcripts
                .claude_projects
                .join("project-a/claude-target.jsonl");
            write_claude_transcript(&target_path, &cwd, &["First prompt", "Latest prompt"]);
            let subagents = roots
                .transcripts
                .claude_projects
                .join("project-a/claude-target/subagents");
            fs::create_dir_all(&subagents).unwrap();
            fs::write(subagents.join("agent-sub1.jsonl"), "{}").unwrap();

            // Unrelated transcripts in other project directories must not be parsed.
            for index in 0..25 {
                let unrelated = roots
                    .transcripts
                    .claude_projects
                    .join(format!("project-other-{index}/unrelated-{index}.jsonl"));
                write_claude_transcript(&unrelated, &cwd, &[&format!("Unrelated {index}")]);
            }

            let listed = discover(&roots)
                .await
                .into_iter()
                .find(|record| record.provider == "claude" && record.id == "claude-target")
                .unwrap();

            let cache = TranscriptCache::default();
            let exact = record_for_roots_with_cache(&roots, "claude", "claude-target", &cache)
                .await
                .unwrap()
                .unwrap();

            assert_eq!(exact, listed);
            assert_eq!(exact.subagent_count, 1);

            // Prove only the target transcript entered the cache (none of the 25 unrelated files).
            let mut unrelated_count = 0;
            for index in 0..25 {
                let unrelated = roots
                    .transcripts
                    .claude_projects
                    .join(format!("project-other-{index}/unrelated-{index}.jsonl"));
                // Rewriting with preserved mtime only stays hidden if the cache already held it.
                rewrite_keeping_modified(
                    &unrelated,
                    &serde_json::json!({
                        "type": "user",
                        "cwd": crate::test_environment::absolute("/other"),
                        "message": {"content": "Changed!"},
                    })
                    .to_string(),
                );
                let outcome = transcript_facts::local_claude(
                    &cache,
                    &unrelated,
                    &format!("unrelated-{index}"),
                );
                if let Some(TranscriptOutcome::Conversation(facts)) = outcome {
                    if facts.local_candidate(1).unwrap().record.title == "Changed!" {
                        unrelated_count += 1;
                    }
                }
            }
            assert_eq!(unrelated_count, 25);
        });
    }

    #[test]
    fn exact_codex_record_matches_full_listing_with_sqlite_and_filename_lookup() {
        tauri::async_runtime::block_on(async {
            let temporary = tempfile::tempdir().unwrap();
            let roots = test_roots(&temporary);
            let cwd = temporary.path().join("workspace");
            fs::create_dir_all(&cwd).unwrap();

            let target_id = "019f0000-0000-7000-8000-000000000111";
            let target_path = roots.transcripts.codex_sessions.join(format!(
                "2026/12/20/rollout-2026-12-20T00-00-00-{target_id}.jsonl"
            ));
            write_codex_rollout(&target_path, target_id, &cwd, "Original prompt");

            // Add a subagent rollout and matching SQLite state database.
            let subagent_path = roots
                .transcripts
                .codex_sessions
                .join("2026/12/20/rollout-2026-12-20T00-01-00-sub-1.jsonl");
            fs::write(
                &subagent_path,
                serde_json::json!({
                    "type": "session_meta",
                    "payload": {
                        "id": "sub-1",
                        "cwd": cwd,
                        "thread_source": "subagent",
                        "source": {"subagent": {"thread_spawn": {"parent_thread_id": target_id}}}
                    }
                })
                .to_string(),
            )
            .unwrap();

            // Provider thread index title override.
            fs::write(
                roots
                    .transcripts
                    .codex_sessions
                    .parent()
                    .unwrap()
                    .join("session_index.jsonl"),
                serde_json::json!({
                    "id": target_id,
                    "thread_name": "Renamed Codex thread"
                })
                .to_string(),
            )
            .unwrap();

            // Add unrelated rollouts that must never be opened by the exact read.
            for index in 0..20 {
                let unrelated_id = format!("019f0000-0000-7000-8000-{index:012}");
                let unrelated_path = roots
                    .transcripts
                    .codex_sessions
                    .join(format!("2026/12/19/rollout-{unrelated_id}.jsonl"));
                write_codex_rollout(&unrelated_path, &unrelated_id, &cwd, "Unrelated");
            }

            let listed = discover(&roots)
                .await
                .into_iter()
                .find(|record| record.provider == "codex" && record.id == target_id)
                .unwrap();

            // Populate state_5.sqlite for O(1) lookup + subagent count.
            let options = SqliteConnectOptions::new()
                .filename(&roots.codex_state_database)
                .create_if_missing(true);
            let mut db = SqliteConnection::connect_with(&options).await.unwrap();
            sqlx::query("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT NOT NULL)")
                .execute(&mut db)
                .await
                .unwrap();
            sqlx::query(
                "CREATE TABLE thread_spawn_edges (\
                 parent_thread_id TEXT NOT NULL, child_thread_id TEXT NOT NULL PRIMARY KEY)",
            )
            .execute(&mut db)
            .await
            .unwrap();
            sqlx::query("INSERT INTO threads (id, rollout_path) VALUES (?, ?)")
                .bind(target_id)
                .bind(target_path.to_string_lossy().as_ref())
                .execute(&mut db)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO thread_spawn_edges (parent_thread_id, child_thread_id) VALUES (?, ?)",
            )
            .bind(target_id)
            .bind("sub-1")
            .execute(&mut db)
            .await
            .unwrap();
            db.close().await.unwrap();

            let cache = TranscriptCache::default();
            let exact_sqlite = record_for_roots_with_cache(&roots, "codex", target_id, &cache)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(exact_sqlite, listed);
            assert_eq!(exact_sqlite.title, "Renamed Codex thread");
            assert_eq!(exact_sqlite.subagent_count, 1);

            // Without SQLite, filename-suffix lookup still resolves the exact rollout.
            fs::remove_file(&roots.codex_state_database).unwrap();
            let exact_filename = record_for_roots_with_cache(&roots, "codex", target_id, &cache)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(exact_filename.id, listed.id);
            assert_eq!(exact_filename.title, listed.title);
            assert_eq!(exact_filename.recent_turns, listed.recent_turns);
            assert_eq!(exact_filename.model, listed.model);
            assert_eq!(exact_filename.effort, listed.effort);
        });
    }

    #[test]
    fn exact_read_hits_shared_stamp_cache_and_refreshes_when_transcript_grows() {
        tauri::async_runtime::block_on(async {
            let temporary = tempfile::tempdir().unwrap();
            let roots = test_roots(&temporary);
            let cwd = temporary.path().join("workspace");
            fs::create_dir_all(&cwd).unwrap();

            let claude_path = roots
                .transcripts
                .claude_projects
                .join("project/claude-cached.jsonl");
            let claude_line = |title: &str| {
                serde_json::json!({
                    "type": "user",
                    "uuid": "origin",
                    "cwd": cwd,
                    "message": {"content": title}
                })
                .to_string()
            };
            fs::create_dir_all(claude_path.parent().unwrap()).unwrap();
            fs::write(&claude_path, claude_line("Original 1title")).unwrap();

            let codex_id = "019f0000-0000-7000-8000-000000000222";
            let codex_path = roots
                .transcripts
                .codex_sessions
                .join(format!("2026/12/20/rollout-{codex_id}.jsonl"));
            let codex_body = |title: &str| {
                [
                    serde_json::json!({
                        "type": "session_meta",
                        "payload": {"id": codex_id, "cwd": cwd}
                    }),
                    serde_json::json!({
                        "type": "event_msg",
                        "payload": {"type": "user_message", "message": title}
                    }),
                ]
                .into_iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .join("\n")
            };
            fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
            fs::write(&codex_path, codex_body("Original 1title")).unwrap();

            let cache = TranscriptCache::default();
            assert_eq!(
                record_for_roots_with_cache(&roots, "claude", "claude-cached", &cache)
                    .await
                    .unwrap()
                    .unwrap()
                    .title,
                "Original 1title"
            );
            assert_eq!(
                record_for_roots_with_cache(&roots, "codex", codex_id, &cache)
                    .await
                    .unwrap()
                    .unwrap()
                    .title,
                "Original 1title"
            );

            // Same byte length + restored mtime -> stamp unchanged -> cache hit!
            rewrite_keeping_modified(&claude_path, &claude_line("Rewritten title"));
            rewrite_keeping_modified(&codex_path, &codex_body("Rewritten title"));
            assert_eq!(
                record_for_roots_with_cache(&roots, "claude", "claude-cached", &cache)
                    .await
                    .unwrap()
                    .unwrap()
                    .title,
                "Original 1title"
            );
            assert_eq!(
                record_for_roots_with_cache(&roots, "codex", codex_id, &cache)
                    .await
                    .unwrap()
                    .unwrap()
                    .title,
                "Original 1title"
            );

            // Grown transcripts move the stamp and refresh cleanly.
            fs::write(
                &claude_path,
                format!(
                    "{}\n{}",
                    claude_line("Rewritten title"),
                    claude_line("Grown Claude prompt")
                ),
            )
            .unwrap();
            fs::write(
                &codex_path,
                format!(
                    "{}\n{}",
                    codex_body("Rewritten title"),
                    serde_json::json!({
                        "type": "event_msg",
                        "payload": {"type": "user_message", "message": "Grown Codex prompt"}
                    })
                ),
            )
            .unwrap();

            let refreshed_claude =
                record_for_roots_with_cache(&roots, "claude", "claude-cached", &cache)
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(refreshed_claude.title, "Grown Claude prompt");
            assert_eq!(refreshed_claude.recent_turns.len(), 2);

            let refreshed_codex = record_for_roots_with_cache(&roots, "codex", codex_id, &cache)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(refreshed_codex.title, "Grown Codex prompt");
            assert_eq!(refreshed_codex.recent_turns.len(), 2);

            // Exact read and full listing share the same cache: rewriting with
            // unchanged stamp stays hidden across the two paths, while removing
            // the worktree still updates workingDirectoryAvailable immediately.
            let latest_claude = fs::read_to_string(&claude_path).unwrap();
            rewrite_keeping_modified(
                &claude_path,
                &latest_claude.replace("Grown Claude prompt", "Hidden Clau1 prompt"),
            );
            let mut listed_candidates = Vec::new();
            super::super::collect_claude_with_cache(
                &roots.transcripts.claude_projects,
                &mut listed_candidates,
                &cache,
            );
            let listed = finalize(listed_candidates).into_iter().next().unwrap();
            assert_eq!(listed.title, "Grown Claude prompt");

            fs::remove_dir_all(&cwd).unwrap();
            let after_removal =
                record_for_roots_with_cache(&roots, "claude", "claude-cached", &cache)
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(after_removal.title, "Grown Claude prompt");
            assert!(!after_removal.working_directory_available);
        });
    }

    #[test]
    fn missing_invalid_sidechain_and_subagent_conversations_return_none_or_error() {
        tauri::async_runtime::block_on(async {
            let temporary = tempfile::tempdir().unwrap();
            let roots = test_roots(&temporary);
            let cwd = temporary.path().join("workspace");
            fs::create_dir_all(&cwd).unwrap();

            // Sidechain Claude transcript is skipped (returns None).
            let sidechain = roots
                .transcripts
                .claude_projects
                .join("project/claude-sidechain.jsonl");
            fs::create_dir_all(sidechain.parent().unwrap()).unwrap();
            fs::write(
                &sidechain,
                serde_json::json!({
                    "type": "user",
                    "uuid": "side",
                    "cwd": cwd,
                    "isSidechain": true,
                    "message": {"content": "Hidden sidechain"}
                })
                .to_string(),
            )
            .unwrap();

            // Subagent Codex transcript is not a top-level conversation (returns None).
            let subagent_id = "019f0000-0000-7000-8000-000000000333";
            let subagent = roots
                .transcripts
                .codex_sessions
                .join(format!("2026/12/20/rollout-{subagent_id}.jsonl"));
            fs::create_dir_all(subagent.parent().unwrap()).unwrap();
            fs::write(
                &subagent,
                serde_json::json!({
                    "type": "session_meta",
                    "payload": {
                        "id": subagent_id,
                        "cwd": cwd,
                        "thread_source": "subagent",
                        "source": {"subagent": {"thread_spawn": {"parent_thread_id": "parent"}}}
                    }
                })
                .to_string(),
            )
            .unwrap();

            let cache = TranscriptCache::default();
            assert_eq!(
                record_for_roots_with_cache(&roots, "claude", "missing-claude", &cache)
                    .await
                    .unwrap(),
                None
            );
            assert_eq!(
                record_for_roots_with_cache(&roots, "codex", "missing-codex", &cache)
                    .await
                    .unwrap(),
                None
            );
            assert_eq!(
                record_for_roots_with_cache(&roots, "claude", "claude-sidechain", &cache)
                    .await
                    .unwrap(),
                None
            );
            assert_eq!(
                record_for_roots_with_cache(&roots, "codex", subagent_id, &cache)
                    .await
                    .unwrap(),
                None
            );
            assert!(
                record_for_roots_with_cache(&roots, "claude", "../escape", &cache)
                    .await
                    .is_err()
            );
            assert!(record_remote(
                "../bad-host",
                &crate::ssh::SshOptions {
                    host: "127.0.0.1".to_string(),
                    port: Some(22),
                    user: "agent".to_string(),
                    auth: Some("auto".to_string()),
                    secret_id: None,
                    password: None,
                    key_path: None,
                    host_key_fingerprints: Vec::new(),
                    ssh_config_alias: None,
                    known_hosts_name: None,
                    route_digest: None,
                    for_phone: false,
                },
                "claude",
                "valid-id"
            )
            .is_err());
        });
    }

    #[test]
    fn non_exact_local_provider_falls_back_to_its_own_collector() {
        tauri::async_runtime::block_on(async {
            let temporary = tempfile::tempdir().unwrap();
            let roots = test_roots(&temporary);
            let cwd = temporary.path().join("pi-work");
            fs::create_dir_all(&cwd).unwrap();
            let pi = roots.transcripts.pi_sessions.join("project/pi-1.jsonl");
            fs::create_dir_all(pi.parent().unwrap()).unwrap();
            fs::write(
                &pi,
                [
                    serde_json::json!({"type": "session", "id": "pi-target", "cwd": cwd}),
                    serde_json::json!({"type": "message", "message": {"role": "user", "content": "Pi prompt"}}),
                ]
                .into_iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            )
            .unwrap();

            let cache = TranscriptCache::default();
            let found = record_for_roots_with_cache(&roots, "pi", "pi-target", &cache)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(found.provider, "pi");
            assert_eq!(found.id, "pi-target");
            assert_eq!(found.title, "Pi prompt");
            assert_eq!(
                record_for_roots_with_cache(&roots, "pi", "pi-missing", &cache)
                    .await
                    .unwrap(),
                None
            );
            assert_eq!(
                record_for_roots_with_cache(&roots, "unknown", "any-id", &cache)
                    .await
                    .unwrap(),
                None
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn remote_locate_scripts_find_exact_claude_and_codex_files_and_reject_traversal() {
        tauri::async_runtime::block_on(async {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap();
            let claude_root = root.join(".claude/projects");
            let target_claude = claude_root.join("project-x/conv-claude-1.jsonl");
            fs::create_dir_all(target_claude.parent().unwrap()).unwrap();
            fs::write(&target_claude, "{}\n").unwrap();
            fs::write(claude_root.join("project-x/other.jsonl"), "{}\n").unwrap();

            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(remote_claude_locate_script(&claude_root, "conv-claude-1"))
                .output()
                .unwrap();
            assert!(output.status.success());
            let parsed = parse_remote_claude_locate_output(
                &claude_root,
                "conv-claude-1",
                &String::from_utf8(output.stdout).unwrap(),
            )
            .unwrap();
            assert_eq!(parsed, vec![target_claude]);

            // Missing Claude conversation completes cleanly with empty list.
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(remote_claude_locate_script(&claude_root, "missing"))
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(
                parse_remote_claude_locate_output(
                    &claude_root,
                    "missing",
                    &String::from_utf8(output.stdout).unwrap(),
                ),
                Some(Vec::new())
            );

            // Reject traversal or non-matching filenames from tampered output.
            assert_eq!(
                parse_remote_claude_locate_output(
                    &claude_root,
                    "conv-claude-1",
                    &format!(
                        "path={}/../escape/conv-claude-1.jsonl\npath={}/project-x/other.jsonl\nDONE\n",
                        claude_root.display(),
                        claude_root.display()
                    ),
                ),
                Some(Vec::new())
            );

            // Codex remote locator: SQLite fast path + subagent count, and find fallback.
            let codex_sessions = root.join(".codex/sessions");
            let codex_archived = root.join(".codex/archived_sessions");
            let codex_id = "019f0000-0000-7000-8000-000000000444";
            let codex_rollout = codex_sessions.join(format!("2026/12/20/rollout-{codex_id}.jsonl"));
            fs::create_dir_all(codex_rollout.parent().unwrap()).unwrap();
            fs::write(&codex_rollout, "{}\n").unwrap();

            // Without SQLite -> find finds the exact rollout.
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(remote_codex_locate_script(
                    &codex_sessions,
                    &codex_archived,
                    codex_id,
                ))
                .output()
                .unwrap();
            assert!(output.status.success());
            let located = parse_remote_codex_locate_output(
                &codex_sessions,
                &codex_archived,
                &String::from_utf8(output.stdout).unwrap(),
            )
            .unwrap();
            assert_eq!(located.paths, vec![codex_rollout.clone()]);
            assert_eq!(located.subagent_count, 0);

            // With SQLite -> resolves rollout_path and subagent_count directly.
            let db_path = root.join(".codex/state_5.sqlite");
            let options = SqliteConnectOptions::new()
                .filename(&db_path)
                .create_if_missing(true);
            let mut db = SqliteConnection::connect_with(&options).await.unwrap();
            sqlx::query("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT NOT NULL)")
                .execute(&mut db)
                .await
                .unwrap();
            sqlx::query(
                "CREATE TABLE thread_spawn_edges (\
                 parent_thread_id TEXT NOT NULL, child_thread_id TEXT NOT NULL PRIMARY KEY)",
            )
            .execute(&mut db)
            .await
            .unwrap();
            sqlx::query("INSERT INTO threads (id, rollout_path) VALUES (?, ?)")
                .bind(codex_id)
                .bind(codex_rollout.to_string_lossy().as_ref())
                .execute(&mut db)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO thread_spawn_edges (parent_thread_id, child_thread_id) VALUES (?, ?), (?, ?)",
            )
            .bind(codex_id)
            .bind("child-1")
            .bind(codex_id)
            .bind("child-2")
            .execute(&mut db)
            .await
            .unwrap();
            db.close().await.unwrap();

            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(remote_codex_locate_script(
                    &codex_sessions,
                    &codex_archived,
                    codex_id,
                ))
                .output()
                .unwrap();
            assert!(output.status.success());
            let located = parse_remote_codex_locate_output(
                &codex_sessions,
                &codex_archived,
                &String::from_utf8(output.stdout).unwrap(),
            )
            .unwrap();
            assert_eq!(located.paths, vec![codex_rollout]);
            assert_eq!(located.subagent_count, 2);
        });
    }

    #[test]
    fn exact_single_read_avoids_scanning_unrelated_large_transcripts() {
        tauri::async_runtime::block_on(async {
            let temporary = tempfile::tempdir().unwrap();
            let roots = test_roots(&temporary);
            let cwd = temporary.path().join("workspace");
            fs::create_dir_all(&cwd).unwrap();

            // 60 unrelated ~200 KB transcripts (30 Claude + 30 Codex) + 1 target Claude + 1 target Codex.
            let filler = serde_json::json!({
                "type": "assistant",
                "message": {"content": [{"type": "text", "text": "x".repeat(2_000)}]}
            })
            .to_string();
            let big_padding = format!("{filler}\n").repeat(100);
            for index in 0..30 {
                let claude_path = roots
                    .transcripts
                    .claude_projects
                    .join(format!("project-{index}/unrelated-claude-{index}.jsonl"));
                fs::create_dir_all(claude_path.parent().unwrap()).unwrap();
                fs::write(
                    &claude_path,
                    format!(
                        "{}\n{big_padding}",
                        serde_json::json!({
                            "type": "user",
                            "uuid": format!("u-{index}"),
                            "cwd": cwd,
                            "message": {"content": format!("Unrelated Claude {index}")}
                        })
                    ),
                )
                .unwrap();

                let codex_id = format!("019f0000-0000-7000-8000-{index:012}");
                let codex_path = roots.transcripts.codex_sessions.join(format!(
                    "2026/12/{:02}/rollout-{codex_id}.jsonl",
                    (index % 28) + 1
                ));
                fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
                fs::write(
                    &codex_path,
                    format!(
                        "{}\n{}\n{big_padding}",
                        serde_json::json!({
                            "type": "session_meta",
                            "payload": {"id": codex_id, "cwd": cwd}
                        }),
                        serde_json::json!({
                            "type": "event_msg",
                            "payload": {"type": "user_message", "message": format!("Unrelated Codex {index}")}
                        }),
                    ),
                )
                .unwrap();
            }

            let target_claude = roots
                .transcripts
                .claude_projects
                .join("project-target/target-claude.jsonl");
            write_claude_transcript(&target_claude, &cwd, &["Target Claude prompt"]);

            let target_codex_id = "019f0000-0000-7000-8000-999999999999";
            let target_codex = roots
                .transcripts
                .codex_sessions
                .join(format!("2026/12/22/rollout-{target_codex_id}.jsonl"));
            write_codex_rollout(&target_codex, target_codex_id, &cwd, "Target Codex prompt");

            let cold_cache = TranscriptCache::default();
            let started = Instant::now();
            let claude_exact =
                record_for_roots_with_cache(&roots, "claude", "target-claude", &cold_cache)
                    .await
                    .unwrap()
                    .unwrap();
            let codex_exact =
                record_for_roots_with_cache(&roots, "codex", target_codex_id, &cold_cache)
                    .await
                    .unwrap()
                    .unwrap();
            let exact_cold_elapsed = started.elapsed();

            let started = Instant::now();
            let claude_warm =
                record_for_roots_with_cache(&roots, "claude", "target-claude", &cold_cache)
                    .await
                    .unwrap()
                    .unwrap();
            let codex_warm =
                record_for_roots_with_cache(&roots, "codex", target_codex_id, &cold_cache)
                    .await
                    .unwrap()
                    .unwrap();
            let exact_warm_elapsed = started.elapsed();

            let list_cache = TranscriptCache::default();
            let started = Instant::now();
            let mut full_cold = Vec::new();
            super::super::collect_claude_with_cache(
                &roots.transcripts.claude_projects,
                &mut full_cold,
                &list_cache,
            );
            super::super::collect_codex_with_cache(
                &roots.transcripts.codex_sessions,
                &mut full_cold,
                &list_cache,
            );
            let listed_cold = finalize(full_cold);
            let list_cold_elapsed = started.elapsed();

            let started = Instant::now();
            let mut full_warm = Vec::new();
            super::super::collect_claude_with_cache(
                &roots.transcripts.claude_projects,
                &mut full_warm,
                &list_cache,
            );
            super::super::collect_codex_with_cache(
                &roots.transcripts.codex_sessions,
                &mut full_warm,
                &list_cache,
            );
            let _listed_warm = finalize(full_warm);
            let list_warm_elapsed = started.elapsed();

            assert_eq!(claude_exact, claude_warm);
            assert_eq!(codex_exact, codex_warm);
            assert_eq!(
                listed_cold
                    .iter()
                    .find(|record| record.id == "target-claude"),
                Some(&claude_exact)
            );
            assert_eq!(
                listed_cold
                    .iter()
                    .find(|record| record.id == target_codex_id),
                Some(&codex_exact)
            );
            assert!(claude_exact.mtime > UNIX_EPOCH.elapsed().map(|_| 0).unwrap_or(0));
            assert!(
                exact_cold_elapsed < Duration::from_secs(5),
                "cold exact reads took {exact_cold_elapsed:?}, warm took {exact_warm_elapsed:?}, \
                 full list cold took {list_cold_elapsed:?}, full list warm took {list_warm_elapsed:?}"
            );
        });
    }
}
