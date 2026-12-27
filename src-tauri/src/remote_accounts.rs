//! SSH credential overlays.
//!
//! The frontend supplies only a provider and a non-secret profile reference.
//! This backend owns the reviewed allowlist, remote path validation, shell
//! program, and credential bytes. Remote Hmux transport is deliberately not
//! implied here: callers explicitly choose either the legacy SSH launch path
//! or the journaled remote-managed broker after this preflight succeeds.

use crate::{accounts, remote_path::RemotePosixPath, ssh};
use crate::shell_words;
use dure_app::provider_credential_environment_policy_v1;
use dure_provider_profile::usage_check::sign_in_renews_itself;
use hmux_client::ProviderStateEnvironment;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static REMOTE_UPLOAD_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccountOverlayReceipt {
    remote_directory: String,
    credential_present: bool,
    #[serde(skip_serializing)]
    remote_home: RemotePosixPath,
    #[serde(skip_serializing)]
    remote_profile_path: RemotePosixPath,
}

impl RemoteAccountOverlayReceipt {
    pub(crate) fn provider_state_environment(
        &self,
        provider: &str,
    ) -> Result<ProviderStateEnvironment, String> {
        let policy = provider_credential_environment_policy_v1(provider).ok_or_else(|| {
            typed_error(
                "remote_credential_alias_unsupported",
                format!("{provider} has no reviewed per-process state root"),
            )
        })?;
        let mut values = BTreeMap::new();
        if provider == "codex" {
            values.insert(
                policy.state_roots()[0].to_string(),
                self.remote_profile_path.to_string(),
            );
            let codex_home = self
                .remote_home
                .join_relative(".codex")
                .map_err(|error| typed_error("remote_credential_overlay_profile_invalid", error))?;
            values.insert(
                policy.state_roots()[1].to_string(),
                codex_home.to_string(),
            );
        } else {
            values.extend(
                policy.state_roots().iter().map(|state_root| {
                    (
                        (*state_root).to_string(),
                        self.remote_profile_path.to_string(),
                    )
                }),
            );
        }
        let removals = policy
            .selected_environment_removals()
            .iter()
            .map(ToString::to_string)
            .collect();
        ProviderStateEnvironment::from_mutations(values, removals).map_err(|error| {
            typed_error("remote_credential_environment_invalid", error.to_string())
        })
    }
}

fn typed_error(code: &str, message: impl AsRef<str>) -> String {
    format!("{code}: {}", message.as_ref())
}

pub(crate) fn validate_remote_directory(
    provider: &str,
    remote_directory: &str,
) -> Result<(), String> {
    let expected_prefix = format!("{provider}-");
    let mut components = remote_directory.split('/');
    let root_name = components.next();
    let accounts_name = components.next();
    let profile_name = components.next();
    let valid = root_name == Some(".dure")
        && accounts_name == Some("accounts")
        && profile_name.is_some_and(|name| {
            name.starts_with(&expected_prefix)
                && name.len() > expected_prefix.len()
                && name.len() <= 256
                && name[expected_prefix.len()..].chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
                })
        })
        && components.next().is_none()
        && remote_directory.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '/')
        });
    if !valid {
        return Err(typed_error(
            "remote_credential_directory_untrusted",
            "remote profile must be a provider-scoped path under .dure/accounts",
        ));
    }
    Ok(())
}

const REMOTE_OVERLAY_SCRIPT: &str = r#"set -eu

operation=$1
provider=$2
remote_directory=$3
require_credential=$4
credential_name=$5
canonical_name=$6
shared_names=$7
tooling_names=$8
append_names=$9
sync_names=${10}
upload_name=${11}
fail_after=${12}
settings_names=${13}

typed_fail() {
  code=$1
  shift
  printf '%s: %s\n' "$code" "$*" >&2
  exit 64
}

exists() {
  [ -e "$1" ] || [ -L "$1" ]
}

owner_of() {
  stat -c %u "$1" 2>/dev/null || stat -f %u "$1"
}

links_of() {
  stat -c %h "$1" 2>/dev/null || stat -f %l "$1"
}

require_real_directory() {
  path=$1
  label=$2
  if [ ! -d "$path" ] || [ -L "$path" ]; then
    typed_fail remote_credential_directory_untrusted "$label must be a real directory"
  fi
  if [ "$(owner_of "$path")" != "$uid" ]; then
    typed_fail remote_credential_directory_untrusted "$label must be owned by the current user"
  fi
}

require_canonical_directory() {
  path=$1
  label=$2
  if [ ! -d "$path" ] || [ -L "$path" ]; then
    typed_fail remote_credential_overlay_source_untrusted "$label must be a real directory"
  fi
  if [ "$(owner_of "$path")" != "$uid" ]; then
    typed_fail remote_credential_overlay_source_untrusted "$label must be owned by the current user"
  fi
}

create_private_directory() {
  path=$1
  label=$2
  if ! exists "$path"; then
    mkdir "$path" 2>/dev/null || {
      exists "$path" ||
        typed_fail remote_credential_overlay_io "create $label"
    }
  fi
  require_real_directory "$path" "$label"
  chmod 700 "$path" || typed_fail remote_credential_overlay_io "secure $label"
}

reserve_canonical_directory() {
  path=$1
  created=0
  if ! exists "$path"; then
    if mkdir "$path" 2>/dev/null; then
      created=1
    else
      exists "$path" ||
        typed_fail remote_credential_overlay_io "reserve canonical shared directory"
    fi
  fi
  require_real_directory "$path" "canonical shared directory"
  if [ "$created" = "1" ]; then
    chmod 700 "$path" ||
      typed_fail remote_credential_overlay_io "secure canonical shared directory"
  fi
}

require_real_file() {
  path=$1
  label=$2
  if [ ! -f "$path" ] || [ -L "$path" ]; then
    typed_fail remote_credential_overlay_source_untrusted "$label must be a real file"
  fi
  if [ "$(owner_of "$path")" != "$uid" ]; then
    typed_fail remote_credential_overlay_source_untrusted "$label must be owned by the current user"
  fi
}

reserve_canonical_append_file() {
  path=$1
  created=0
  if ! exists "$path"; then
    if (umask 077; set -C; : > "$path") 2>/dev/null; then
      created=1
    else
      exists "$path" ||
        typed_fail remote_credential_overlay_io "reserve canonical append file"
    fi
  fi
  require_real_file "$path" "canonical append file"
  if [ "$created" = "1" ]; then
    chmod 600 "$path" ||
      typed_fail remote_credential_overlay_io "secure canonical append file"
  fi
}

acquire_lock() {
  attempts=0
  unmade=0
  while ! mkdir "$lock" 2>/dev/null; do
    if ! exists "$lock"; then
      # Nobody has it. A few times in a row means that none can be made.
      unmade=$((unmade + 1))
      if [ "$unmade" -lt 4 ]; then continue; fi
      start_as_it_is "create the profile lock"
      return 0
    fi
    unmade=0
    attempts=$((attempts + 1))
    require_real_directory "$lock" "profile lock"
    lock_pid=
    if [ -f "$lock/owner" ] && [ ! -L "$lock/owner" ]; then
      lock_pid=$(sed -n '1p' "$lock/owner" 2>/dev/null || true)
    fi
    case "$lock_pid" in
      ''|*[!0-9]*)
        if [ "$attempts" -gt 3 ]; then
          rm -f "$lock/owner" 2>/dev/null || true
          rmdir "$lock" 2>/dev/null || true
        fi
        ;;
      *)
        if ! kill -0 "$lock_pid" 2>/dev/null; then
          rm -f "$lock/owner" 2>/dev/null || true
          rmdir "$lock" 2>/dev/null || true
        fi
        ;;
    esac
    if [ "$attempts" -ge 20 ]; then
      typed_fail remote_credential_overlay_lock_failed "timed out waiting for the profile lock"
    fi
    sleep 1
  done
  if ! printf '%s\n' "$$" 2>/dev/null > "$lock/owner"; then
    rm -f "$lock/owner" 2>/dev/null || true
    rmdir "$lock" 2>/dev/null || true
    start_as_it_is "create the profile lock"
    return 0
  fi
  holds_lock=1
  chmod 600 "$lock/owner"
}

release_lock() {
  if [ "$holds_lock" = 0 ]; then return 0; fi
  rm -f "$lock/owner" 2>/dev/null || true
  rmdir "$lock" 2>/dev/null || true
}

record_created() {
  if [ -z "$journal" ]; then return 0; fi
  printf 'C\t%s\t-\n' "$1" >> "$journal"
}

record_created_directory() {
  if [ -z "$journal" ]; then return 0; fi
  printf 'D\t%s\t-\n' "$1" >> "$journal"
}

record_replaced() {
  printf 'R\t%s\t%s\n' "$1" "$2" >> "$journal"
}

after_mutation() {
  mutations=$((mutations + 1))
  if [ -n "$fail_after" ] && [ "$mutations" -eq "$fail_after" ]; then
    typed_fail remote_credential_overlay_fault_injected "test mutation boundary"
  fi
}

rollback() {
  [ -n "${journal:-}" ] && [ -f "$journal" ] || return 0
  awk '{ rows[NR]=$0 } END { for (i=NR; i>0; i--) print rows[i] }' "$journal" |
    while IFS="$(printf '\t')" read -r kind destination backup; do
      case "$kind" in
        C) rm -f "$destination" 2>/dev/null || true ;;
        D) rmdir "$destination" 2>/dev/null || true ;;
        R)
          rm -f "$destination" 2>/dev/null || true
          mv "$backup" "$destination" 2>/dev/null || true
          ;;
      esac
    done
}

# The account's settings files follow the provider's own here. Before one is
# replaced that has something a person set, it is linked under a second name.
# A host with a Dure backend merges the two instead (kept_settings.rs).
record_name=.dure-kept-settings-v1
kept_copies=5
as_it_is=0
holds_lock=0

# The SHA-256 digest of the input.
if command -v sha256sum >/dev/null 2>&1; then
  digest() { sha256sum | cut -c1-64; }
elif command -v shasum >/dev/null 2>&1; then
  digest() { shasum -a 256 | cut -c1-64; }
elif command -v openssl >/dev/null 2>&1; then
  digest() { openssl dgst -sha256 | sed 's/^.*= *//'; }
else
  # Nothing is known of the last launch then, so more is kept.
  digest() { cat >/dev/null; }
fi

is_settings_file() {
  case " $settings_names " in *" $1 "*) return 0 ;; esac
  return 1
}

# The settings in a file, a line each, with their place. What differs only in
# its layout may count as another setting: that costs a copy, and no setting.
# What Codex saves by itself is left out, unless "$3" is "all".
list_settings() {
  if [ ! -r "$2" ]; then return 1; fi
  case "$1" in
    *.toml)
      LC_ALL=C awk -v all="${3:-}" '
        function out(line) { print line, ++seen[line] }
        function quotes(line) { return gsub(/"""/, "", line) + gsub(/\047\047\047/, "", line) }
        function is_codexs(line) {
          if (all != "") return 0
          if (line ~ /^\[(tui|notice|tui\.model_availability_nux)\]$/) return 1
          if (line ~ /^\[(notice\.external_config_migration_prompts|projects\.)[^]]*\]$/) return 1
          if (line == table) return 0
          if (table == "[tui]") return line ~ /^screen_reader_detection_done *= *(true|false)$/
          if (table == "[tui.model_availability_nux]") return line ~ /= *[0-9]+$/
          if (table ~ /^\[notice\.external/) return line ~ /= *([0-9]+|true|false)$/
          if (table ~ /^\[projects\./) return line ~ /^trust_level *= *"trusted"$/
          return 0
        }
        {
          sub(/\r$/, "")
          closes = quotes($0) % 2
          if (in_text) { at++; out(place key at " " $0); if (closes) in_text = 0; next }
          gsub(/^[ \t]+|[ \t]+$/, "")
          if ($0 == "") next
          in_text = closes
          if (/^#/) { out($0); next }
          if (/^\[/) {
            if (/^\[\[/) { elements++; element = $0 " " elements " " }
            table = $0; entered = 0
            if (is_codexs($0)) next
          } else if (is_codexs($0)) next
          # A table of Codex counts only once something else is in it, so that
          # one more of them moves no other setting.
          if (!entered) { entered = 1; place = element table " "; key = ""; at = 0 }
          if ($0 == table) out(place)
          else if (match($0, /^("[^"]*"|\047[^\047]*\047|[A-Za-z0-9_.-]+)([ \t.]+("[^"]*"|\047[^\047]*\047|[A-Za-z0-9_.-]+))*[ \t]*=/)) {
            key = substr($0, 1, RLENGTH) " "; at = 0
            out(place $0)
          } else {
            at++
            out(place key at " " $0)
          }
        }' "$2"
      ;;
    *.json)
      LC_ALL=C awk '
        function out(line) { print line, ++seen[line] }
        function place(  level, names) {
          for (level = 1; level <= depth; level++)
            names = names (kind[level] == "{" ? key[level] : at[level]) " "
          return names
        }
        {
          line = $0
          while (1) {
            sub(/^[ \t\r]+/, "", line)
            if (line == "") break
            if (!match(line, /^("([^"\\]|\\.)*"|[][{},:]|[^][{},: \t\r"]+)/)) { out(place() line); break }
            token = substr(line, 1, RLENGTH); line = substr(line, RLENGTH + 1)
            if (token == ":") names_next[depth] = 0
            else if (token == ",") { if (kind[depth] == "{") names_next[depth] = 1; else at[depth]++ }
            else if (token == "}" || token == "]") { if (depth > 0) depth-- }
            else if (names_next[depth] && token ~ /^"/) key[depth] = token
            else {
              out(place() token)
              if (token != "{" && token != "[") continue
              kind[++depth] = token; key[depth] = ""; at[depth] = 0; names_next[depth] = token == "{"
            }
          }
        }' "$2"
      ;;
    # One text, so one setting.
    *) LC_ALL=C awk '{ text = text $0 "\001" } END { if (NR) print text }' "$2" ;;
  esac
}

# The lines of "$1" that are not in "$2". Settings go through pipes only, never
# into a command's arguments, which other users of the host can read.
missing_from() {
  { printf '%s\n' "$2"; printf '\002\n'; printf '%s\n' "$1"; } | LC_ALL=C awk '
    $0 == "\002" { rest = 1; next }
    !rest { has[$0] = 1; next }
    $0 != "" && !($0 in has)'
}

# Whether an account's file is as the last launch wrote it, which the record
# tells by a digest. It holds no setting.
is_as_written() {
  if ! exists "$profile/$record_name"; then return 1; fi
  grep -qxF "$1 $(printf '%s' "$2" | digest)" "$profile/$record_name"
}

# The time for a copy's name: now, or a second after the newest copy, so that a
# clock set back never makes the newest the oldest.
copy_time() {
  LC_ALL=C awk -v newest="$1" -v now="$(date -u +%Y-%m-%dT%H%M%SZ)" '
    BEGIN {
      if (newest "" < now "") { print now; exit }
      year = substr(newest, 1, 4) + 0; month = substr(newest, 6, 2) + 0; day = substr(newest, 9, 2) + 0
      hour = substr(newest, 12, 2) + 0; minute = substr(newest, 14, 2) + 0; second = substr(newest, 16, 2) + 1
      split("31 28 31 30 31 30 31 31 30 31 30 31", days, " ")
      if ((year % 4 == 0 && year % 100 != 0) || year % 400 == 0) days[2] = 29
      if (second > 59) { second = 0; minute++ }
      if (minute > 59) { minute = 0; hour++ }
      if (hour > 23) { hour = 0; day++ }
      if (day > days[month]) { day = 1; month++ }
      if (month > 12) { month = 1; year++ }
      printf "%04d-%02d-%02dT%02d%02d%02dZ\n", year, month, day, hour, minute, second
    }'
}

# Keeps the account's file when somebody has changed it since the last launch
# and something in it is not in the next one. Returns 1 when it can't. A launch
# that fails later leaves the copy: it has cost nothing then, and lost nothing.
keep_before_replacing() {
  own=$(list_settings "$1" "$2") && next=$(list_settings "$1" "$3") || return 1
  if is_as_written "$1" "$own"; then return 0; fi
  lost=$(missing_from "$own" "$next") || return 1
  if [ -z "$lost" ]; then return 0; fi

  newest=
  holder=
  for copy in "$2".kept-????-??-??T??????Z; do
    if ! exists "$copy"; then continue; fi
    newest=$copy
    held=$(list_settings "$1" "$copy") && missing=$(missing_from "$lost" "$held") || continue
    if [ -z "$missing" ]; then holder=$copy; fi
  done
  if [ -n "$holder" ] && [ "$holder" = "$newest" ]; then return 0; fi
  kept_at=$(copy_time "${newest##*.kept-}") && [ -n "$kept_at" ] || return 1
  if [ -n "$holder" ]; then
    # Lost again: the copy that has it becomes the newest.
    mv "$holder" "$2.kept-$kept_at" 2>/dev/null || return 1
  else
    ln "$2" "$2.kept-$kept_at" 2>/dev/null || return 1
  fi
}

# Removes the oldest copies of a file beyond the last few.
prune_copies() {
  copies=0
  for copy in "$1".kept-????-??-??T??????Z; do
    if exists "$copy"; then copies=$((copies + 1)); fi
  done
  for copy in "$1".kept-????-??-??T??????Z; do
    if [ "$copies" -le "$kept_copies" ]; then return 0; fi
    rm -f "$copy" 2>/dev/null || true
    copies=$((copies - 1))
  done
}

# The digest of what this launch writes, for the next one.
stage_record() {
  staged="$stage/sync-$record_name"
  last="$profile/$record_name"
  printf '' > "$staged" && chmod 600 "$staged" || return 1
  for name in $settings_names; do
    if [ -f "$stage/sync-$name" ]; then
      written=$(list_settings "$name" "$stage/sync-$name") || return 1
      written=$(printf '%s' "$written" | digest)
      if [ -n "$written" ]; then printf '%s %s\n' "$name" "$written" >> "$staged" || return 1; fi
    elif exists "$last"; then
      # The provider's own is gone, and the account's stays as it was written.
      grep -F "$name " "$last" >> "$staged" || true
    fi
  done
  if ! exists "$last"; then return 0; fi
  ln "$last" "$stage/backup-$record_name" 2>/dev/null
}

# Whether an account's file says the same as the provider's own.
says_the_same() {
  if [ ! -f "$2" ] || [ ! -r "$2" ] || [ ! -f "$3" ] || [ -L "$3" ] || [ ! -r "$3" ]; then return 1; fi
  if [ "$(owner_of "$3")" != "$uid" ]; then return 1; fi
  # Codex adds to its file by itself. Any other has to be the same to the byte:
  # with a mistake in it, Claude would leave out every rule.
  case "$1" in *.toml) ;; *) cmp -s "$2" "$3"; return ;; esac
  homes=$(list_settings "$1" "$2") || return 1
  which=
  # Then a folder the account trusts may be one the provider's own does not.
  case "$homes" in *untrusted*) which=all; homes=$(list_settings "$1" "$2" all) || return 1 ;; esac
  accounts=$(list_settings "$1" "$3" "$which") || return 1
  [ "$accounts" = "$homes" ]
}

# Nothing can be written. The launch goes on when there is nothing to write:
# every settings file says the same as the provider's own. This script doesn't
# know which settings are limits, so it starts no account on others.
start_as_it_is() {
  if [ "$operation" != prepare ]; then typed_fail remote_credential_overlay_io "$1"; fi
  for name in $settings_names; do
    if ! exists "$canonical/$name"; then continue; fi
    if ! says_the_same "$name" "$canonical/$name" "$profile/$name"; then
      typed_fail remote_credential_overlay_io "$1. The account's files can't be written on this host, and $name there differs from the provider's own"
    fi
  done
  as_it_is=1
}

cleanup_stage() {
  [ -n "${stage:-}" ] || return 0
  [ -d "$stage" ] || return 0
  find "$stage" -mindepth 1 -maxdepth 1 -exec rm -f -- {} \; 2>/dev/null || true
  rmdir "$stage" 2>/dev/null || true
}

finish() {
  status=$?
  trap - EXIT HUP INT TERM
  if [ "$committed" -ne 1 ]; then rollback; fi
  cleanup_stage
  release_lock
  exit "$status"
}

case "$HOME" in
  *'
'*) typed_fail remote_credential_directory_untrusted "remote home contains a control character" ;;
esac
home=$(CDPATH= cd -- "$HOME" && pwd -P) ||
  typed_fail remote_credential_directory_untrusted "remote home is unavailable"
uid=$(id -u)
require_real_directory "$home" "remote home"

dure="$home/.dure"
legacy="$home/.hebbian"
if exists "$legacy" && [ ! -L "$legacy" ]; then
  require_real_directory "$legacy" "legacy app root"
fi
if [ -L "$legacy" ]; then
  if [ "$(owner_of "$legacy")" != "$uid" ]; then
    typed_fail remote_credential_directory_untrusted "legacy app root alias must be owned by the current user"
  fi
  legacy_target=$(readlink "$legacy") ||
    typed_fail remote_credential_directory_untrusted "inspect legacy app root alias"
  legacy_target_valid=0
  case "$legacy_target" in
    .dure|"$dure") legacy_target_valid=1 ;;
    /*)
      if [ -d "$dure" ] && [ ! -L "$dure" ]; then
        legacy_target_resolved=$(CDPATH= cd -- "$legacy" && pwd -P) || true
        dure_resolved=$(CDPATH= cd -- "$dure" && pwd -P) || true
        if [ -n "$legacy_target_resolved" ] && [ "$legacy_target_resolved" = "$dure_resolved" ]; then
          legacy_target_valid=1
        fi
      fi
      ;;
  esac
  if [ "$legacy_target_valid" != "1" ]; then
    typed_fail remote_credential_directory_untrusted "legacy app root alias must point directly to the home .dure directory"
  fi
fi
account_root="$dure/accounts"
profile="$home/$remote_directory"
profile_name=${remote_directory##*/}
canonical="$home/$canonical_name"
lock="$account_root/.overlay-lock-$profile_name"

create_private_directory "$dure" "Dure root"
if [ -L "$legacy" ]; then
  legacy_resolved=$(CDPATH= cd -- "$legacy" && pwd -P) ||
    typed_fail remote_credential_directory_untrusted "resolve legacy app root alias"
  if [ "$legacy_resolved" != "$dure" ]; then
    typed_fail remote_credential_directory_untrusted "legacy app root alias must resolve to the Dure root"
  fi
fi
create_private_directory "$account_root" "account root"
create_private_directory "$profile" "profile directory"
create_private_directory "$canonical" "canonical provider state"

stage=
journal=
acquire_lock
committed=0
mutations=0
trap finish EXIT HUP INT TERM
if [ "$as_it_is" = 0 ]; then
  stage="$profile/.overlay-stage-$$-$(date +%s)"
  if mkdir "$stage" 2>/dev/null; then
    chmod 700 "$stage"
    journal="$stage/journal"
    : > "$journal"
    chmod 600 "$journal"
  else
    stage=
    start_as_it_is "create transaction stage"
  fi
fi

credential="$profile/$credential_name"

harden_credential() {
  require_real_file "$credential" "$provider credential"
  credential_links=$(links_of "$credential")
  if [ "$credential_links" = "2" ]; then
    recovered_upload=
    for candidate in "$profile"/.hebbian-upload-*; do
      if ! exists "$candidate"; then continue; fi
      if [ -f "$candidate" ] && [ ! -L "$candidate" ] &&
         [ "$(owner_of "$candidate")" = "$uid" ] &&
         [ "$credential" -ef "$candidate" ]; then
        if [ -n "$recovered_upload" ]; then
          typed_fail remote_credential_file_untrusted "$provider credential has ambiguous upload links"
        fi
        recovered_upload=$candidate
      fi
    done
    if [ -n "$recovered_upload" ]; then
      rm -f "$recovered_upload" ||
        typed_fail remote_credential_overlay_io "remove committed upload residue"
      credential_links=$(links_of "$credential")
    fi
  fi
  if [ "$credential_links" != "1" ]; then
    typed_fail remote_credential_file_untrusted "$provider credential must have one link"
  fi
  chmod 600 "$credential" ||
    typed_fail remote_credential_overlay_io "secure provider credential"
}

# Claude Code on macOS keeps a sign-in made there in the Keychain, under its
# folder's digest (claude_login.rs). Only whether it is there is asked.
in_keychain() {
  [ "$provider" = claude ] && [ -x /usr/bin/security ] || return 1
  service="Claude Code-credentials-$(printf '%s' "$profile" | digest | cut -c1-8)"
  /usr/bin/security find-generic-password -s "$service" >/dev/null 2>&1
}

if exists "$credential"; then
  harden_credential
  credential_present=1
elif in_keychain; then
  credential_present=1
else
  credential_present=0
fi

if [ "$operation" = "discard" ]; then
  case "$upload_name" in
    .hebbian-upload-[A-Za-z0-9_-]*) rm -f "$profile/$upload_name" ;;
    *) typed_fail remote_credential_upload_untrusted "unexpected upload artifact name" ;;
  esac
  committed=1
  exit 0
fi

if [ "$operation" = "commit" ]; then
  case "$upload_name" in
    .hebbian-upload-[A-Za-z0-9_-]*) ;;
    *) typed_fail remote_credential_upload_untrusted "unexpected upload artifact name" ;;
  esac
  upload="$profile/$upload_name"
  require_real_file "$upload" "uploaded credential"
  chmod 600 "$upload" ||
    typed_fail remote_credential_overlay_io "secure uploaded credential"
  if exists "$credential"; then
    harden_credential
    if cmp -s "$upload" "$credential"; then
      rm -f "$upload"
    else
      rm -f "$upload"
      typed_fail remote_credential_conflict "remote profile already has different credentials"
    fi
  else
    if ln "$upload" "$credential" 2>/dev/null; then
      rm -f "$upload" ||
        typed_fail remote_credential_overlay_io "finish uploaded credential publish"
      harden_credential
    elif exists "$credential"; then
      harden_credential
      if cmp -s "$upload" "$credential"; then
        rm -f "$upload"
      else
        rm -f "$upload"
        typed_fail remote_credential_conflict "remote profile was concurrently logged in"
      fi
    else
      typed_fail remote_credential_overlay_io "publish uploaded credential"
    fi
  fi
  committed=1
  printf 'profile=%s\nhome=%s\nprofile_path=%s\ncredential_present=1\n' "$remote_directory" "$home" "$profile"
  exit 0
fi

if [ "$operation" != "prepare" ]; then
  typed_fail remote_credential_overlay_operation_unsupported "unknown operation"
fi

for name in $shared_names; do
  source="$canonical/$name"
  destination="$profile/$name"
  reserve_canonical_directory "$source"
  if exists "$destination"; then
    if [ ! -L "$destination" ]; then
      typed_fail remote_credential_overlay_wrong_type "shared directory entry must be a symlink"
    fi
    if [ "$(readlink "$destination")" != "$source" ]; then
      typed_fail remote_credential_overlay_wrong_target "shared directory points outside canonical state"
    fi
  else
    ln -s "$source" "$destination" ||
      typed_fail remote_credential_overlay_io "publish shared directory"
    record_created "$destination"
    after_mutation
  fi
done

ensure_profile_parent_directories() {
  relative=$1
  parent=${relative%/*}
  if [ "$parent" = "$relative" ]; then return 0; fi
  old_ifs=$IFS
  IFS=/
  set -- $parent
  IFS=$old_ifs
  destination_parent=$profile
  for component do
    destination_parent="$destination_parent/$component"
    if exists "$destination_parent"; then
      require_real_directory "$destination_parent" "shared tooling parent"
      chmod 700 "$destination_parent" ||
        typed_fail remote_credential_overlay_io "secure shared tooling parent"
      continue
    fi
    mkdir "$destination_parent" ||
      typed_fail remote_credential_overlay_io "create shared tooling parent"
    record_created_directory "$destination_parent"
    chmod 700 "$destination_parent" ||
      typed_fail remote_credential_overlay_io "secure shared tooling parent"
    after_mutation
  done
}

select_canonical_tooling_directory() {
  relative=$1
  old_ifs=$IFS
  IFS=/
  set -- $relative
  IFS=$old_ifs
  source=$canonical
  for component do
    case "$component" in
      ''|.|..)
        typed_fail remote_credential_overlay_policy_invalid "shared tooling path must be relative"
        ;;
    esac
    source="$source/$component"
    if ! exists "$source"; then return 1; fi
    require_canonical_directory "$source" "canonical shared tooling directory"
  done
}

for name in $tooling_names; do
  if ! select_canonical_tooling_directory "$name"; then continue; fi
  ensure_profile_parent_directories "$name"
  destination="$profile/$name"
  if exists "$destination"; then
    if [ ! -L "$destination" ]; then
      typed_fail remote_credential_overlay_wrong_type "shared tooling entry must be a symlink"
    fi
    if [ "$(readlink "$destination")" != "$source" ]; then
      typed_fail remote_credential_overlay_wrong_target "shared tooling entry points outside canonical state"
    fi
  else
    ln -s "$source" "$destination" ||
      typed_fail remote_credential_overlay_io "publish shared tooling directory"
    record_created "$destination"
    after_mutation
  fi
done

for name in $append_names; do
  source="$canonical/$name"
  destination="$profile/$name"
  reserve_canonical_append_file "$source"
  if exists "$destination"; then
    require_real_file "$destination" "shared append entry"
    if [ ! "$source" -ef "$destination" ]; then
      typed_fail remote_credential_overlay_wrong_target "shared append entry is not the canonical inode"
    fi
  else
    ln "$source" "$destination" ||
      typed_fail remote_credential_overlay_io "publish shared append file"
    record_created "$destination"
    after_mutation
  fi
done

stage_file() {
  source="$canonical/$1"
  destination="$profile/$1"
  if ! exists "$source"; then return 0; fi
  require_real_file "$source" "canonical spawn state"
  temporary="$stage/sync-$1"
  cp "$source" "$temporary" 2>/dev/null && chmod 600 "$temporary" || return 1
  if ! exists "$destination"; then return 0; fi
  require_real_file "$destination" "spawn-synced entry"
  ln "$destination" "$stage/backup-$1" 2>/dev/null || return 1
  if is_settings_file "$1"; then keep_before_replacing "$1" "$destination" "$temporary"; fi
}

# Everything that takes room comes first, so that none of the account's files
# has changed when it fails.
stage_spawn_state() {
  if exists "$profile/$record_name"; then
    require_real_file "$profile/$record_name" "record of the last launch"
  fi
  for spawn_name in $sync_names; do stage_file "$spawn_name" || return 1; done
  stage_record
}

# Whether a file is still the one that was staged to be replaced.
is_as_staged() {
  if exists "$2"; then [ "$1" -ef "$2" ]; else ! exists "$1"; fi
}

if [ "$as_it_is" = 0 ] && ! stage_spawn_state; then
  start_as_it_is "stage spawn state"
fi

if [ "$as_it_is" = 0 ]; then
  # The record goes first: a launch that is killed leaves one that knows less of
  # the account's files, never one that takes a person's setting for another's.
  for spawn_name in $record_name $sync_names; do
    destination="$profile/$spawn_name"
    temporary="$stage/sync-$spawn_name"
    backup="$stage/backup-$spawn_name"
    if ! exists "$temporary"; then continue; fi
    attempts=0
    while ! is_as_staged "$destination" "$backup"; do
      # A session that still runs has saved the file meanwhile.
      attempts=$((attempts + 1))
      if [ "$attempts" -gt 3 ]; then
        typed_fail remote_credential_overlay_io "$spawn_name keeps changing"
      fi
      rm -f "$backup"
      stage_file "$spawn_name" || typed_fail remote_credential_overlay_io "stage spawn state"
    done
    if exists "$backup"; then
      mv "$temporary" "$destination" ||
        typed_fail remote_credential_overlay_io "publish spawn state"
      record_replaced "$destination" "$backup"
    else
      ln "$temporary" "$destination" ||
        typed_fail remote_credential_overlay_io "publish spawn state"
      rm -f "$temporary" ||
        typed_fail remote_credential_overlay_io "finish spawn state publish"
      record_created "$destination"
    fi
    after_mutation
  done
fi

if [ "$require_credential" = "1" ] && [ "$credential_present" != "1" ]; then
  typed_fail remote_credential_unavailable "remote profile has no credential"
fi

if [ "$as_it_is" = 0 ]; then
  for name in $settings_names; do prune_copies "$profile/$name"; done
fi
committed=1
printf 'profile=%s\nhome=%s\nprofile_path=%s\ncredential_present=%s\n' "$remote_directory" "$home" "$profile" "$credential_present"
"#;

fn overlay_command(
    operation: &str,
    provider: &str,
    remote_directory: &str,
    require_credential: bool,
    upload_name: &str,
    fail_after: Option<usize>,
) -> Result<String, String> {
    validate_remote_directory(provider, remote_directory)?;
    if matches!(operation, "commit" | "discard")
        && (!upload_name.starts_with(".hebbian-upload-")
            || upload_name.len() == ".hebbian-upload-".len()
            || !upload_name.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
            }))
    {
        return Err(typed_error(
            "remote_credential_upload_untrusted",
            "unexpected upload artifact name",
        ));
    }
    let policy = accounts::reviewed_overlay_policy(provider)?;
    let arguments = shell_words::join([
        operation.to_string(),
        provider.to_string(),
        remote_directory.to_string(),
        if require_credential { "1" } else { "0" }.to_string(),
        policy.credential_file_name.to_string(),
        policy.canonical_directory_name.to_string(),
        policy.shared_directories.join(" "),
        policy.shared_tooling_directories.join(" "),
        policy.append_files.join(" "),
        policy.spawn_sync_files.join(" "),
        upload_name.to_string(),
        fail_after
            .map(|value| value.to_string())
            .unwrap_or_default(),
        policy.settings_file_names().join(" "),
    ]);
    Ok(format!(
        "/bin/sh -s -- {arguments} <<'HEBBIAN_REMOTE_OVERLAY_V1'\n{REMOTE_OVERLAY_SCRIPT}\nHEBBIAN_REMOTE_OVERLAY_V1"
    ))
}

fn receipt_from_result(
    result: ssh::ExecResult,
    remote_directory: &str,
) -> Result<RemoteAccountOverlayReceipt, String> {
    if result.code != 0 {
        let detail = result.stderr.trim();
        return Err(if detail.is_empty() {
            typed_error(
                "remote_credential_overlay_failed",
                format!("remote overlay exited with status {}", result.code),
            )
        } else {
            detail.to_string()
        });
    }
    let profile_matches = result
        .stdout
        .lines()
        .any(|line| line == format!("profile={remote_directory}"));
    let credential_present = result
        .stdout
        .lines()
        .any(|line| line == "credential_present=1");
    let remote_home = result
        .stdout
        .split('\n')
        .find_map(|line| line.strip_prefix("home="))
        .and_then(|value| RemotePosixPath::from_absolute(value).ok())
        .ok_or_else(|| {
            typed_error(
                "remote_credential_overlay_receipt_invalid",
                "remote overlay omitted its absolute home",
            )
        })?;
    let remote_profile_path = result
        .stdout
        .split('\n')
        .find_map(|line| line.strip_prefix("profile_path="))
        .and_then(|value| RemotePosixPath::from_absolute(value).ok())
        .ok_or_else(|| {
            typed_error(
                "remote_credential_overlay_receipt_invalid",
                "remote overlay omitted its absolute profile path",
            )
        })?;
    let expected_profile = remote_home
        .join_relative(remote_directory)
        .map_err(|error| typed_error("remote_credential_overlay_receipt_invalid", error))?;
    if remote_profile_path != expected_profile {
        return Err(typed_error(
            "remote_credential_overlay_receipt_invalid",
            "remote overlay profile path changed",
        ));
    }
    if !profile_matches {
        return Err(typed_error(
            "remote_credential_overlay_receipt_invalid",
            "remote overlay did not return the expected profile receipt",
        ));
    }
    Ok(RemoteAccountOverlayReceipt {
        remote_directory: remote_directory.to_string(),
        credential_present,
        remote_home,
        remote_profile_path,
    })
}

pub fn prepare(
    opts: &ssh::SshOptions,
    provider: &str,
    remote_directory: &str,
    require_credential: bool,
) -> Result<RemoteAccountOverlayReceipt, String> {
    let command = overlay_command(
        "prepare",
        provider,
        remote_directory,
        require_credential,
        "",
        None,
    )?;
    receipt_from_result(ssh::exec_once(opts, &command)?, remote_directory)
}

/// The one place a sign-in leaves this computer. One that renews itself goes
/// only when the person chose to share it: `shared_sign_in_chosen`.
pub fn copy_account(
    opts: &ssh::SshOptions,
    provider: &str,
    local_directory: &str,
    remote_directory: &str,
    shared_sign_in_chosen: bool,
) -> Result<Vec<String>, String> {
    validate_remote_directory(provider, remote_directory)?;
    let home = std::env::var("HOME").map_err(|error| error.to_string())?;
    let (credential_name, credential_bytes) =
        accounts::read_profile_credential(provider, &home, local_directory)?;
    require_choice_to_share(provider, &credential_bytes, shared_sign_in_chosen)?;
    prepare(opts, provider, remote_directory, false)?;

    let sequence = REMOTE_UPLOAD_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let upload_name = format!(
        ".hebbian-upload-{}-{timestamp}-{sequence}",
        std::process::id()
    );
    let upload_path = format!("{remote_directory}/{upload_name}");
    if let Err(error) = ssh::upload(
        opts,
        &upload_path,
        &credential_bytes,
        ssh::UploadCheck::Size,
    ) {
        if let Ok(command) = overlay_command(
            "discard",
            provider,
            remote_directory,
            false,
            &upload_name,
            None,
        ) {
            let _ = ssh::exec_once(opts, &command);
        }
        return Err(typed_error("remote_credential_upload_failed", error));
    }

    let commit_command = overlay_command(
        "commit",
        provider,
        remote_directory,
        false,
        &upload_name,
        None,
    )?;
    receipt_from_result(ssh::exec_once(opts, &commit_command)?, remote_directory)?;
    Ok(vec![credential_name])
}

fn require_choice_to_share(
    provider: &str,
    credential: &[u8],
    shared_sign_in_chosen: bool,
) -> Result<(), String> {
    if shared_sign_in_chosen || !sign_in_renews_itself(provider, credential) {
        return Ok(());
    }
    Err(typed_error(
        "remote_credential_copy_needs_choice",
        "this sign-in renews itself, so copying it needs the person's choice",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::fixture_executable::write_fixture_executable;
    use serde_json::json;

    #[test]
    fn a_sign_in_that_renews_itself_is_copied_only_when_the_person_chose_it() {
        let renewing = br#"{"claudeAiOauth":{"accessToken":"a-secret","refreshToken":"r-secret"}}"#;
        let refused = require_choice_to_share("claude", renewing, false).unwrap_err();
        assert!(
            refused.starts_with("remote_credential_copy_needs_choice: "),
            "{refused}"
        );
        assert!(!refused.contains("secret"), "{refused}");
        assert_eq!(require_choice_to_share("claude", renewing, true), Ok(()));

        let long_lived = br#"{"OPENAI_API_KEY":"key","tokens":null}"#;
        assert_eq!(require_choice_to_share("codex", long_lived, false), Ok(()));
    }

    #[test]
    fn remote_profile_name_has_a_hostile_input_bound() {
        assert!(validate_remote_directory(
            "codex",
            ".dure/accounts/codex-work"
        )
        .is_ok());
        assert!(validate_remote_directory(
            "codex",
            &format!(".dure/accounts/codex-{}", "x".repeat(251))
        )
        .is_err());
    }
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;
    use std::process::Command;

    fn run(
        home: &Path,
        operation: &str,
        provider: &str,
        remote_directory: &str,
        require_credential: bool,
        upload_name: &str,
        fail_after: Option<usize>,
    ) -> std::process::Output {
        let command = overlay_command(
            operation,
            provider,
            remote_directory,
            require_credential,
            upload_name,
            fail_after,
        )
        .unwrap();
        Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .env("HOME", home)
            .output()
            .unwrap()
    }

    fn fixture(provider: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let canonical = home.join(
            accounts::reviewed_overlay_policy(provider)
                .unwrap()
                .canonical_directory_name,
        );
        std::fs::create_dir(&canonical).unwrap();
        (temp, home)
    }

    /// The name the script looks for is the one Claude Code's sign-in has.
    /// The keychain is one of its own, listed only for the disposable HOME.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "creates a keychain; run it on a disposable Mac"]
    fn a_sign_in_claude_code_keeps_in_the_keychain_counts_on_a_macos_server() {
        use dure_provider_profile::claude_login::claude_keychain_service;

        let (_temp, home) = fixture("claude");
        // macOS keeps no keychain list for a home without this folder.
        std::fs::create_dir_all(home.join("Library/Preferences")).unwrap();
        let keychain = home.join("probe.keychain-db");
        let keychain = keychain.to_str().unwrap();
        let security = |args: &[&str]| {
            let output = Command::new("/usr/bin/security")
                .args(args)
                .env("HOME", &home)
                .output()
                .unwrap();
            assert!(output.status.success(), "{} {output:?}", args[0]);
        };
        security(&["create-keychain", "-p", "", keychain]);
        security(&["list-keychains", "-d", "user", "-s", keychain]);

        let directory = ".dure/accounts/claude-work";
        let prepare = || {
            let output = run(&home, "prepare", "claude", directory, false, "", None);
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        let signed_out = prepare();
        assert!(signed_out.contains("credential_present=0"), "{signed_out}");
        let profile = signed_out
            .lines()
            .find_map(|line| line.strip_prefix("profile_path="))
            .unwrap();
        let item = |action: &str, profile: &str| {
            let service = claude_keychain_service(Some(profile));
            let mut args = vec![action, "-s", &service];
            if action == "add-generic-password" {
                args.extend(["-a", "probe", "-w", "stand-in"]);
            }
            args.push(keychain);
            security(&args);
        };

        // Another folder's sign-in is not this one's.
        item("add-generic-password", &format!("{profile}-other"));
        assert!(prepare().contains("credential_present=0"));
        item("add-generic-password", profile);
        assert!(prepare().contains("credential_present=1"));
        assert!(run(&home, "prepare", "claude", directory, true, "", None)
            .status
            .success());
        item("delete-generic-password", profile);
        assert!(prepare().contains("credential_present=0"));
    }

    #[test]
    fn receipt_binds_absolute_remote_profile_paths_for_managed_launch() {
        let receipt = receipt_from_result(
            ssh::ExecResult {
                stdout: "profile=.dure/accounts/codex-work\ncredential_present=1\nhome=/home/agent's workspace\nprofile_path=/home/agent's workspace/.dure/accounts/codex-work\n".to_string(),
                stderr: String::new(),
                code: 0,
            },
            ".dure/accounts/codex-work",
        )
        .unwrap();
        let environment = receipt.provider_state_environment("codex").unwrap();
        assert_eq!(
            environment.values().get("CODEX_HOME").map(String::as_str),
            Some("/home/agent's workspace/.dure/accounts/codex-work")
        );
        assert_eq!(
            environment
                .values()
                .get("CODEX_SQLITE_HOME")
                .map(String::as_str),
            Some("/home/agent's workspace/.codex")
        );
        assert_eq!(
            environment.removals(),
            &std::collections::BTreeSet::from([
                "CODEX_ACCESS_TOKEN".into(),
                "CODEX_API_KEY".into(),
                "OPENAI_API_KEY".into(),
                "OPENAI_FEDERATION_RULE_ID".into(),
                "OPENAI_IDENTITY_TOKEN_FILE".into(),
            ])
        );

        let claude_receipt = receipt_from_result(
            ssh::ExecResult {
                stdout: "profile=.dure/accounts/claude-work\ncredential_present=1\nhome=/home/agent\nprofile_path=/home/agent/.dure/accounts/claude-work\n".to_string(),
                stderr: String::new(),
                code: 0,
            },
            ".dure/accounts/claude-work",
        )
        .unwrap();
        let claude_environment = claude_receipt.provider_state_environment("claude").unwrap();
        for state_root in ["ANTHROPIC_CONFIG_DIR", "CLAUDE_CONFIG_DIR"] {
            assert_eq!(
                claude_environment
                    .values()
                    .get(state_root)
                    .map(String::as_str),
                Some("/home/agent/.dure/accounts/claude-work"),
                "{state_root} did not select the remote profile",
            );
        }

        let changed = receipt_from_result(
            ssh::ExecResult {
                stdout: "profile=.dure/accounts/codex-work\ncredential_present=1\nhome=/home/agent\nprofile_path=/tmp/codex-work\n".to_string(),
                stderr: String::new(),
                code: 0,
            },
            ".dure/accounts/codex-work",
        )
        .unwrap_err();
        assert!(changed.starts_with("remote_credential_overlay_receipt_invalid:"));
    }

    #[test]
    fn prepares_reviewed_links_and_atomic_spawn_state_with_private_permissions() {
        let (_temp, home) = fixture("codex");
        let canonical = home.join(".codex");
        std::fs::write(canonical.join("config.toml"), b"model = 'shared'").unwrap();

        let output = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let profile = home.join(".dure/accounts/codex-work");
        let policy = accounts::reviewed_overlay_policy("codex").unwrap();
        for name in policy.shared_directories {
            assert_eq!(
                std::fs::read_link(profile.join(name)).unwrap(),
                std::fs::canonicalize(canonical.join(name)).unwrap()
            );
        }
        for name in policy.append_files {
            let source = std::fs::metadata(canonical.join(name)).unwrap();
            let shared = std::fs::metadata(profile.join(name)).unwrap();
            assert_eq!((source.dev(), source.ino()), (shared.dev(), shared.ino()));
        }
        assert_eq!(
            std::fs::read(profile.join("config.toml")).unwrap(),
            b"model = 'shared'"
        );
        assert_eq!(
            std::fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(profile.join("config.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    /// The SSH client sends a command as one packet and refuses one from about
    /// 34.7 KB on, below the app's own bound for a command.
    #[test]
    fn the_script_fits_in_one_packet_of_the_ssh_client() {
        for provider in ["codex", "claude"] {
            let directory = format!(".dure/accounts/{provider}-{}", "x".repeat(200));
            let upload = format!(".hebbian-upload-{}", "x".repeat(60));
            let command = overlay_command("commit", provider, &directory, true, &upload, None);
            let bytes = command.unwrap().len();
            assert!(bytes < 32 * 1024, "{provider}: {bytes} bytes");
        }
    }

    /// One launch on a Host, with the folder of its commands in front.
    fn launch(home: &Path, provider: &str, commands: Option<&Path>) -> std::process::Output {
        let directory = format!(".dure/accounts/{provider}-work");
        let command = overlay_command("prepare", provider, &directory, false, "", None).unwrap();
        let path = std::env::var("PATH").unwrap();
        let path = commands.map_or(path.clone(), |commands| {
            format!("{}:{path}", commands.display())
        });
        Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .env("HOME", home)
            .env("PATH", path)
            .output()
            .unwrap()
    }

    fn launched(home: &Path, provider: &str) {
        let output = launch(home, provider, None);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success() && errors.is_empty(), "{errors}");
    }

    /// The kept copies of one settings file, oldest first.
    fn kept(home: &Path, provider: &str, name: &str) -> Vec<std::path::PathBuf> {
        let folder = home.join(format!(".dure/accounts/{provider}-work"));
        let mut copies: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let file = path.file_name().unwrap().to_str().unwrap();
                file.starts_with(&format!("{name}.kept-"))
            })
            .collect();
        copies.sort();
        copies
    }

    const SERVER: &str =
        "\n[mcp_servers.demo]\ncommand = \"true\"\n\n[mcp_servers.demo.env]\nTOKEN = \"qa-token\"\n";

    #[test]
    fn a_setting_changed_on_a_host_is_kept_when_its_file_is_replaced() {
        for (provider, name, shared, next, own) in [
            (
                "codex",
                "config.toml",
                "model = \"a\"\n".to_string(),
                "model = \"b\"\n".to_string(),
                format!("model = \"a\"\n{SERVER}"),
            ),
            (
                "claude",
                "settings.json",
                "{\n  \"theme\": \"dark\"\n}\n".into(),
                "{\n  \"theme\": \"light\"\n}\n".into(),
                "{\n  \"theme\": \"dark\",\n  \"enabledPlugins\": {\n    \"a@b\": true\n  }\n}"
                    .into(),
            ),
            (
                "claude",
                "CLAUDE.md",
                "Be brief.\n".into(),
                "Be thorough.\n".into(),
                "Mine.\n".into(),
            ),
        ] {
            let (_temp, home) = fixture(provider);
            let policy = accounts::reviewed_overlay_policy(provider).unwrap();
            let canonical = home.join(policy.canonical_directory_name).join(name);
            let path = home.join(format!(".dure/accounts/{provider}-work/{name}"));
            std::fs::write(&canonical, &shared).unwrap();
            launched(&home, provider);
            launched(&home, provider);
            std::fs::write(&canonical, &next).unwrap();
            launched(&home, provider);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), next);
            assert!(
                kept(&home, provider, name).is_empty(),
                "{name}: nothing of a person's"
            );

            std::fs::write(&path, &own).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
            let before = std::fs::metadata(&path).unwrap();
            for _ in 0..2 {
                launched(&home, provider);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), next);
            }
            let copies = kept(&home, provider, name);
            assert_eq!(copies.len(), 1, "{name}");
            let copy = std::fs::metadata(&copies[0]).unwrap();
            assert_eq!((copy.ino(), copy.mode()), (before.ino(), before.mode()));
            assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), own);
        }
    }

    /// What Codex saves at a start by itself, and the trust it gives a folder.
    #[test]
    fn an_ordinary_launch_on_a_host_keeps_nothing() {
        let (_temp, home) = fixture("codex");
        let path = home.join(".dure/accounts/codex-work/config.toml");
        std::fs::write(home.join(".codex/config.toml"), "model = \"a\"\n").unwrap();
        launched(&home, "codex");
        for launch in 0..3 {
            let saved = format!(
                "model = \"a\"\n\n[tui]\nscreen_reader_detection_done = true\n\n\
                 [tui.model_availability_nux]\n\"gpt-{launch}\" = {launch}\n\n\
                 [projects.\"/fixture/{launch}\"]\ntrust_level = \"trusted\"\n"
            );
            std::fs::write(&path, saved).unwrap();
            launched(&home, "codex");
        }
        let shared =
            "model = \"a\"\n[tui]\ntheme = \"x\"\n# servers\n[mcp_servers.a]\ncommand = \"x\"\n";
        std::fs::write(home.join(".codex/config.toml"), shared).unwrap();
        launched(&home, "codex");
        let table = "[tui.model_availability_nux]\n\"gpt\" = 1\n# servers";
        std::fs::write(&path, shared.replace("# servers", table)).unwrap();
        launched(&home, "codex");
        assert!(kept(&home, "codex", "config.toml").is_empty());
        let refused = "[projects.\"/fixture\"]\ntrust_level = \"untrusted\"\n";
        std::fs::write(&path, format!("model = \"a\"\n\n{refused}")).unwrap();
        launched(&home, "codex");
        assert_eq!(kept(&home, "codex", "config.toml").len(), 1);
    }

    #[test]
    fn a_host_keeps_the_last_five_copies_and_the_same_loss_once() {
        let (_temp, home) = fixture("codex");
        let folder = home.join(".dure/accounts/codex-work");
        std::fs::write(home.join(".codex/config.toml"), "model = \"a\"\n").unwrap();
        launched(&home, "codex");
        for day in 1..=7 {
            let copy = folder.join(format!("config.toml.kept-2026-01-0{day}T000000Z"));
            std::fs::write(copy, format!("model = \"own-{day}\"\n")).unwrap();
        }
        let mine = folder.join("config.toml.kept-mine");
        std::fs::write(&mine, "").unwrap();
        // Lost once more: the copy that has it becomes the newest.
        std::fs::write(folder.join("config.toml"), "model = \"own-5\"\n").unwrap();
        launched(&home, "codex");
        let copies: Vec<_> = kept(&home, "codex", "config.toml")
            .iter()
            .filter(|path| **path != mine)
            .map(|path| std::fs::read_to_string(path).unwrap())
            .collect();
        let expected = [3, 4, 6, 7, 5].map(|day| format!("model = \"own-{day}\"\n"));
        assert_eq!(copies, expected);
        assert!(mine.exists());
    }

    /// How many copies there are when a person makes `own` of the home's file
    /// and it is replaced by the home's again.
    fn copies_of(provider: &str, name: &str, home_has: &str, own: &str) -> usize {
        let (_temp, home) = fixture(provider);
        let canonical = home.join(format!(".{provider}")).join(name);
        std::fs::write(&canonical, home_has).unwrap();
        launched(&home, provider);
        let path = home.join(format!(".dure/accounts/{provider}-work/{name}"));
        std::fs::write(&path, own).unwrap();
        launched(&home, provider);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), home_has);
        let copies = kept(&home, provider, name);
        for copy in &copies {
            assert_eq!(std::fs::read_to_string(copy).unwrap(), own);
        }
        copies.len()
    }

    #[test]
    fn a_host_finds_a_changed_setting_wherever_it_stands() {
        let skill = |path: &str, on: bool| {
            format!("[[skills.config]]\npath = \"{path}\"\nenabled = {on}\n")
        };
        let hook =
            |matcher: &str, commands: &[&str]| json!({"matcher": matcher, "hooks": commands});
        let hooks = |entries: [serde_json::Value; 2]| {
            serde_json::to_string_pretty(&json!({"hooks": {"PreToolUse": entries}})).unwrap()
        };
        for (what, name, home_has, own) in [
            (
                "a table with a remark, after what Codex saves",
                "config.toml",
                "model = \"a\"\n".to_string(),
                "model = \"a\"\n[tui.model_availability_nux]\n\"gpt\" = 1\n\
                 [mcp_servers.demo] # for team=ops\ncommand = \"x\"\n"
                    .to_string(),
            ),
            (
                "a line of a text that looks like a remark",
                "config.toml",
                "instructions = \"\"\"\nBe brief.\n\"\"\"\n".into(),
                "instructions = \"\"\"\nBe brief.\n# Never push to main.\n\"\"\"\n".into(),
            ),
            (
                "a line of a text that looks like what Codex saves",
                "config.toml",
                "model = \"a\"\n".into(),
                "model = \"a\"\nx = '''\n[tui.model_availability_nux]\n\"a\" = 5\n'''\n".into(),
            ),
            (
                "one of two elements with the same names",
                "config.toml",
                skill("/a", false) + &skill("/b", true),
                skill("/a", true) + &skill("/b", true),
            ),
            (
                "the order of a list",
                "config.toml",
                "args = [\n  \"a\",\n  \"b\",\n]\n".into(),
                "args = [\n  \"b\",\n  \"a\",\n]\n".into(),
            ),
            (
                "an entry moved to another list",
                "config.toml",
                "on = [\n  \"a\",\n]\noff = [\n]\n".into(),
                "on = [\n]\noff = [\n  \"a\",\n]\n".into(),
            ),
            (
                "a setting moved to another table",
                "config.toml",
                "[a]\nx = true\n[b]\ny = true\n".into(),
                "[a]\ny = true\n[b]\nx = true\n".into(),
            ),
            (
                "a backslash, a percent sign and no end of the line",
                "config.toml",
                "model = \"a\"\n".into(),
                "model = \"-n \\\\c %s\"".into(),
            ),
            (
                "a hook that another matcher has as well",
                "hooks.json",
                hooks([hook("Bash", &["one"]), hook("Edit", &["two"])]),
                hooks([hook("Bash", &["one"]), hook("Edit", &["two", "one"])]),
            ),
        ] {
            assert_eq!(copies_of("codex", name, &home_has, &own), 1, "{what}");
        }
        let home_has = "{\n  \"env\": {\n    \"A\": \"1\"\n  }\n}\n";
        let own = "{\n  \"env\": {\n    \"A\": \"1\"\n  }, \"model\": \"opus\"\n}\n";
        assert_eq!(copies_of("claude", "settings.json", home_has, own), 1);
        let own = "{\"env\":{\"A\":\"1\",\"B\":\"\\\"}, \\\\\"}}";
        assert_eq!(copies_of("claude", "settings.json", home_has, own), 1);
        assert_eq!(
            copies_of("claude", "CLAUDE.md", "One.\nTwo.\n", "One.\n"),
            1
        );

        // Another layout is no other setting.
        let own = "{\"env\":{\"A\":\"1\"}}";
        assert_eq!(copies_of("claude", "settings.json", home_has, own), 0);
        assert_eq!(
            copies_of(
                "codex",
                "config.toml",
                "a = 1\nb = 2\n",
                "a = 1\r\n\r\n  b = 2"
            ),
            0
        );
    }

    /// Whatever cannot be written, an account starts only when its files say
    /// what the provider's own say: this script knows no limits.
    #[test]
    fn a_host_without_room_starts_an_account_only_on_the_homes_settings() {
        let trusted = "\n[projects.\"/fixture\"]\ntrust_level = \"trusted\"\n";
        let refused = "[projects.\"/fixture\"]\ntrust_level = \"untrusted\"\n";
        let limited = "sandbox_mode = \"read-only\"\n";
        let open = "sandbox_mode = \"danger-full-access\"\n";
        for command in ["mkdir", "cp", "ln"] {
            for (what, home_has, own, starts) in [
                ("the same", limited, format!("{limited}{trusted}"), true),
                ("a broken line", limited, format!("{limited}]\n"), false),
                ("looser", limited, open.to_string(), false),
                ("without the limit", limited, String::new(), false),
                ("a server", limited, format!("{limited}{SERVER}"), false),
                (
                    "trust the home refuses",
                    refused,
                    trusted.to_string(),
                    false,
                ),
            ] {
                let (temp, home) = fixture("codex");
                let folder = home.join(".dure/accounts/codex-work");
                let path = folder.join("config.toml");
                std::fs::write(home.join(".codex/config.toml"), home_has).unwrap();
                launched(&home, "codex");
                std::fs::write(&path, &own).unwrap();
                let commands = temp.path().join("commands");
                std::fs::create_dir(&commands).unwrap();
                put_command(
                    &commands,
                    command,
                    "echo 'No space left on device' >&2; exit 1",
                );
                let output = launch(&home, "codex", Some(&commands));
                let errors = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.success(),
                    starts,
                    "{command} {what}: {errors}"
                );
                if !starts {
                    assert!(
                        errors.contains("remote_credential_overlay_io: "),
                        "{errors}"
                    );
                    assert!(
                        errors.contains("differs from the provider's own"),
                        "{errors}"
                    );
                }
                assert_eq!(
                    std::fs::read_to_string(&path).unwrap(),
                    own,
                    "{command} {what}"
                );
                let left: Vec<_> = std::fs::read_dir(&folder)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .filter(|name| name.contains(".kept-") || name.contains("stage"))
                    .collect();
                assert!(left.is_empty(), "{command} {what}: {left:?}");
                launched(&home, "codex");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), home_has);
            }
        }
    }

    /// Claude leaves out every rule of a file with a mistake in it.
    #[test]
    fn a_host_without_room_starts_no_claude_on_a_broken_file() {
        let rules = "{\"permissions\": {\"deny\": [\"Bash\"]}}";
        for (own, starts) in [
            (rules.to_string(), true),
            (rules.replacen('}', "", 1), false),
            (rules.replacen(':', "", 1), false),
        ] {
            let (temp, home) = fixture("claude");
            std::fs::write(home.join(".claude/settings.json"), rules).unwrap();
            launched(&home, "claude");
            let path = home.join(".dure/accounts/claude-work/settings.json");
            std::fs::write(&path, &own).unwrap();
            let commands = temp.path().join("commands");
            std::fs::create_dir(&commands).unwrap();
            put_command(&commands, "cp", "exit 1");
            let output = launch(&home, "claude", Some(&commands));
            assert_eq!(output.status.success(), starts, "{own}");
        }
    }

    /// A program of this name in front of the Host's own.
    fn put_command(commands: &Path, name: &str, script: &str) {
        let path = commands.join(name);
        write_fixture_executable(&path, format!("#!/bin/sh\n{script}\n"));
    }

    /// The path of a program of this computer.
    fn program(name: &str) -> String {
        let path = std::env::var_os("PATH").unwrap();
        let found = std::env::split_paths(&path).map(|folder| folder.join(name));
        let found = found.into_iter().find(|program| program.exists()).unwrap();
        found.display().to_string()
    }

    /// At every point a launch can fail, the person's file is the live one or a
    /// copy, and the next launch has it once.
    #[test]
    fn a_failed_launch_on_a_host_loses_no_setting() {
        for fail_after in 1.. {
            let (_temp, home) = fixture("codex");
            let directory = ".dure/accounts/codex-work";
            let path = home.join(directory).join("config.toml");
            let canonical = home.join(".codex/config.toml");
            std::fs::write(&canonical, "model = \"a\"\n").unwrap();
            std::fs::write(home.join(".codex/hooks.json"), "{}\n").unwrap();
            launched(&home, "codex");
            let own = format!("model = \"a\"\n{SERVER}");
            std::fs::write(&path, &own).unwrap();
            std::fs::write(&canonical, "model = \"b\"\n").unwrap();
            let output = run(
                &home,
                "prepare",
                "codex",
                directory,
                false,
                "",
                Some(fail_after),
            );
            if output.status.success() {
                assert!(fail_after > 3, "the record and both files are published");
                break;
            }
            assert_eq!(std::fs::read_to_string(&path).unwrap(), own, "{fail_after}");
            launched(&home, "codex");
            let copies = kept(&home, "codex", "config.toml");
            assert_eq!(copies.len(), 1, "{fail_after}");
            assert_eq!(
                std::fs::read_to_string(&copies[0]).unwrap(),
                own,
                "{fail_after}"
            );
        }
    }

    #[test]
    fn a_launch_refused_on_a_host_takes_nothing_of_the_homes_for_a_persons() {
        let (_temp, home) = fixture("codex");
        let canonical = home.join(".codex/config.toml");
        std::fs::write(&canonical, "model = \"a\"\n").unwrap();
        launched(&home, "codex");
        std::fs::write(&canonical, "model = \"b\"\n").unwrap();
        let directory = ".dure/accounts/codex-work";
        let output = run(&home, "prepare", "codex", directory, true, "", None);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(errors.contains("remote_credential_unavailable"), "{errors}");
        launched(&home, "codex");
        assert!(kept(&home, "codex", "config.toml").is_empty());
    }

    #[test]
    fn a_setting_saved_while_a_host_prepares_the_launch_is_kept() {
        let (temp, home) = fixture("codex");
        std::fs::write(home.join(".codex/config.toml"), "model = \"a\"\n").unwrap();
        launched(&home, "codex");
        let path = home.join(".dure/accounts/codex-work/config.toml");
        let saved = temp.path().join("saved");
        std::fs::write(&saved, format!("model = \"a\"\n{SERVER}")).unwrap();
        let commands = temp.path().join("commands");
        std::fs::create_dir(&commands).unwrap();
        // A session saves as Codex does, by a new file in place of the old one.
        let script = format!(
            "'{ln}' \"$@\" && if [ -f '{saved}' ]; then '{mv}' '{saved}' '{path}'; fi",
            saved = saved.display(),
            path = path.display(),
            mv = program("mv"),
            ln = program("ln"),
        );
        put_command(&commands, "ln", &script);
        let output = launch(&home, "codex", Some(&commands));
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!saved.exists());
        let copies = kept(&home, "codex", "config.toml");
        assert_eq!(copies.len(), 1);
        assert!(std::fs::read_to_string(&copies[0])
            .unwrap()
            .ends_with(SERVER));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "model = \"a\"\n");
    }

    #[test]
    fn a_host_whose_clock_was_set_back_keeps_the_newest_copy() {
        let (_temp, home) = fixture("codex");
        let folder = home.join(".dure/accounts/codex-work");
        std::fs::write(home.join(".codex/config.toml"), "model = \"a\"\n").unwrap();
        launched(&home, "codex");
        for minute in 55..60 {
            let copy = folder.join(format!("config.toml.kept-2099-12-31T23{minute}59Z"));
            std::fs::write(copy, format!("model = \"own-{minute}\"\n")).unwrap();
        }
        std::fs::write(folder.join("config.toml"), "model = \"newest\"\n").unwrap();
        launched(&home, "codex");
        let copies = kept(&home, "codex", "config.toml");
        assert_eq!(copies.len(), 5);
        assert!(
            copies[4].ends_with("config.toml.kept-2100-01-01T000000Z"),
            "{copies:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&copies[4]).unwrap(),
            "model = \"newest\"\n"
        );
    }

    /// Then Dure can't know what the home had, so it keeps more, not less.
    #[test]
    fn a_host_that_can_make_no_digest_keeps_every_changed_file() {
        let (temp, home) = fixture("claude");
        let commands = temp.path().join("commands");
        std::fs::create_dir(&commands).unwrap();
        for name in [
            "awk", "cat", "chmod", "cmp", "cp", "cut", "date", "find", "grep", "id", "ln", "mkdir",
            "mv", "readlink", "rm", "rmdir", "sed", "sleep", "sort", "stat",
        ] {
            std::os::unix::fs::symlink(program(name), commands.join(name)).unwrap();
        }
        let directory = ".dure/accounts/claude-work";
        let command = overlay_command("prepare", "claude", directory, false, "", None).unwrap();
        let launch = || {
            let mut shell = Command::new("/bin/sh");
            shell
                .args(["-c", &command])
                .env("HOME", &home)
                .env("PATH", &commands);
            let output = shell.output().unwrap();
            let errors = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success() && errors.is_empty(), "{errors}");
        };
        std::fs::write(home.join(".claude/CLAUDE.md"), "One.\n").unwrap();
        launch();
        launch();
        assert!(kept(&home, "claude", "CLAUDE.md").is_empty());
        std::fs::write(home.join(directory).join("CLAUDE.md"), "Mine.\n").unwrap();
        launch();
        let copies = kept(&home, "claude", "CLAUDE.md");
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "Mine.\n");
    }

    #[test]
    fn a_record_that_links_to_a_folder_is_refused() {
        let (temp, home) = fixture("codex");
        std::fs::write(home.join(".codex/config.toml"), "model = \"a\"\n").unwrap();
        launched(&home, "codex");
        let (record, elsewhere) = (
            home.join(".dure/accounts/codex-work/.dure-kept-settings-v1"),
            temp.path().join("elsewhere"),
        );
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &record).unwrap();
        let output = launch(&home, "codex", None);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(errors.contains("record of the last launch"), "{errors}");
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    /// A launch that could not take the lock leaves another one's alone.
    #[test]
    fn a_launch_without_the_lock_does_not_release_it() {
        let (temp, home) = fixture("codex");
        std::fs::write(home.join(".codex/config.toml"), "model = \"a\"\n").unwrap();
        launched(&home, "codex");
        let lock = home.join(".dure/accounts/.overlay-lock-codex-work");
        let commands = temp.path().join("commands");
        std::fs::create_dir(&commands).unwrap();
        // No lock can be made, and another launch takes it meanwhile.
        put_command(&commands, "mkdir", "exit 1");
        let script = format!(
            "'{}' -p '{}'; exec '{}' \"$@\"",
            program("mkdir"),
            lock.display(),
            program("readlink"),
        );
        put_command(&commands, "readlink", &script);
        let output = launch(&home, "codex", Some(&commands));
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{errors}");
        assert!(lock.exists());
    }

    #[test]
    fn the_record_on_a_host_holds_no_name_and_no_value() {
        let (_temp, home) = fixture("codex");
        std::fs::write(home.join(".codex/config.toml"), SERVER).unwrap();
        launched(&home, "codex");
        let record = home.join(".dure/accounts/codex-work/.dure-kept-settings-v1");
        let content = std::fs::read_to_string(&record).unwrap();
        for secret in ["qa-token", "TOKEN", "demo", "mcp_servers"] {
            assert!(!content.contains(secret), "{content}");
        }
        let digest = content.strip_prefix("config.toml ").unwrap().trim_end();
        assert!(digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(std::fs::metadata(&record).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn existing_remote_profile_converges_onto_canonical_standalone_tooling() {
        let (_temp, home) = fixture("codex");
        let remote_directory = ".dure/accounts/codex-work";
        let first = run(&home, "prepare", "codex", remote_directory, false, "", None);
        assert!(
            first.status.success(),
            "{}",
            String::from_utf8_lossy(&first.stderr)
        );

        let standalone = home.join(".codex/packages/standalone");
        std::fs::create_dir_all(standalone.join("current")).unwrap();
        std::fs::write(standalone.join("current/codex"), b"remote provider").unwrap();
        let interrupted = run(
            &home,
            "prepare",
            "codex",
            remote_directory,
            false,
            "",
            Some(2),
        );
        assert!(!interrupted.status.success());
        assert!(!home.join(remote_directory).join("packages").exists());

        let second = run(&home, "prepare", "codex", remote_directory, false, "", None);
        assert!(
            second.status.success(),
            "{}",
            String::from_utf8_lossy(&second.stderr)
        );

        let profile = home.join(remote_directory);
        assert_eq!(
            std::fs::read_link(profile.join("packages/standalone")).unwrap(),
            std::fs::canonicalize(&standalone).unwrap()
        );
        assert_eq!(
            std::fs::read(profile.join("packages/standalone/current/codex")).unwrap(),
            b"remote provider"
        );
        assert!(!profile.join("auth.json").exists());
    }

    #[test]
    fn remote_canonical_tooling_rejects_a_symlinked_parent_directory() {
        let (temp, home) = fixture("codex");
        let external_packages = temp.path().join("external-packages");
        std::fs::create_dir(&external_packages).unwrap();
        std::os::unix::fs::symlink(&external_packages, home.join(".codex/packages")).unwrap();

        let output = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );

        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .starts_with("remote_credential_overlay_source_untrusted:"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!home.join(".dure/accounts/codex-work/packages").exists());
    }

    #[test]
    fn accepts_only_the_exact_dure_compatibility_alias() {
        let (_temp, home) = fixture("codex");
        std::os::unix::fs::symlink(".dure", home.join(".hebbian")).unwrap();
        let accepted = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(
            accepted.status.success(),
            "{}",
            String::from_utf8_lossy(&accepted.stderr)
        );

        let (_absolute_temp, absolute_home) = fixture("codex");
        std::fs::create_dir(absolute_home.join(".dure")).unwrap();
        std::os::unix::fs::symlink(
            absolute_home.join(".dure"),
            absolute_home.join(".hebbian"),
        )
        .unwrap();
        let accepted = run(
            &absolute_home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(
            accepted.status.success(),
            "{}",
            String::from_utf8_lossy(&accepted.stderr)
        );

        let (_other_temp, other_home) = fixture("codex");
        let outside = other_home.parent().unwrap().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, other_home.join(".hebbian")).unwrap();
        let rejected = run(
            &other_home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr)
            .contains("remote_credential_directory_untrusted"));
        assert!(!other_home.join(".dure").exists());
        assert!(!outside.join("accounts").exists());

        let (_file_temp, file_home) = fixture("codex");
        let legacy_file = file_home.join(".hebbian");
        std::fs::write(&legacy_file, b"not a directory").unwrap();
        let rejected = run(
            &file_home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr)
            .contains("remote_credential_directory_untrusted"));
        assert_eq!(std::fs::read(&legacy_file).unwrap(), b"not a directory");
        assert!(!file_home.join(".dure").exists());
    }

    #[test]
    fn dure_credentials_coexist_with_owned_real_legacy_runtime_directory() {
        let (_temp, home) = fixture("codex");
        let legacy_runtime = home.join(".hebbian/bin");
        std::fs::create_dir_all(&legacy_runtime).unwrap();
        let legacy_session = legacy_runtime.join("hebbian-session");
        std::fs::write(&legacy_session, b"existing remote session runtime").unwrap();
        let legacy_root = home.join(".hebbian");
        let legacy_mode_before = std::fs::metadata(&legacy_root)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;

        let output = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(home.join(".dure/accounts/codex-work").is_dir());
        assert_eq!(
            std::fs::read(&legacy_session).unwrap(),
            b"existing remote session runtime"
        );
        assert!(!std::fs::symlink_metadata(&legacy_root)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::metadata(&legacy_root)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            legacy_mode_before
        );
    }

    #[test]
    fn wrong_shared_target_fails_closed_without_touching_either_target() {
        let (_temp, home) = fixture("codex");
        let canonical = home.join(".codex");
        let outside = home.join("outside");
        std::fs::create_dir(canonical.join("sessions")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let profile = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&profile).unwrap();
        std::os::unix::fs::symlink(&outside, profile.join("sessions")).unwrap();

        let output = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains("remote_credential_overlay_wrong_target"));
        assert_eq!(
            std::fs::read_link(profile.join("sessions")).unwrap(),
            outside
        );
    }

    #[test]
    fn injected_failure_rolls_back_every_published_entry() {
        let (_temp, home) = fixture("codex");
        std::fs::create_dir(home.join(".codex/sessions")).unwrap();
        std::fs::write(home.join(".codex/history.jsonl"), b"history").unwrap();

        let output = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            Some(2),
        );
        assert!(!output.status.success());
        let profile = home.join(".dure/accounts/codex-work");
        assert!(!profile.join("sessions").exists());
        assert!(!profile.join("history.jsonl").exists());
    }

    #[test]
    fn a_retry_repairs_valid_crash_residue_without_deleting_unknown_state() {
        let (_temp, home) = fixture("codex");
        std::fs::write(home.join(".codex/config.toml"), b"current").unwrap();
        let profile = home.join(".dure/accounts/codex-work");
        let stale = profile.join(".overlay-stage-dead");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("unknown"), b"preserve").unwrap();

        let output = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            false,
            "",
            None,
        );
        assert!(output.status.success());
        assert_eq!(
            std::fs::read(profile.join("config.toml")).unwrap(),
            b"current"
        );
        assert_eq!(std::fs::read(stale.join("unknown")).unwrap(), b"preserve");
    }

    #[test]
    fn different_profiles_remain_isolated_during_concurrent_preparation() {
        let (_temp, home) = fixture("claude");
        std::fs::create_dir(home.join(".claude/projects")).unwrap();
        let home_a = home.clone();
        let first = std::thread::spawn(move || {
            run(
                &home_a,
                "prepare",
                "claude",
                ".dure/accounts/claude-a",
                false,
                "",
                None,
            )
        });
        let home_b = home.clone();
        let second = std::thread::spawn(move || {
            run(
                &home_b,
                "prepare",
                "claude",
                ".dure/accounts/claude-b",
                false,
                "",
                None,
            )
        });
        assert!(first.join().unwrap().status.success());
        assert!(second.join().unwrap().status.success());
        assert!(home
            .join(".dure/accounts/claude-a/projects")
            .is_symlink());
        assert!(home
            .join(".dure/accounts/claude-b/projects")
            .is_symlink());
    }

    #[test]
    fn credential_commit_is_idempotent_but_never_overwrites_a_different_login() {
        let (_temp, home) = fixture("codex");
        let remote_directory = ".dure/accounts/codex-work";
        assert!(
            run(&home, "prepare", "codex", remote_directory, false, "", None,)
                .status
                .success()
        );
        let profile = home.join(remote_directory);
        let other_profile = home.join(".dure/accounts/codex-other");
        std::fs::create_dir(&other_profile).unwrap();
        std::fs::write(other_profile.join("auth.json"), b"other-profile").unwrap();
        std::fs::write(profile.join(".hebbian-upload-first"), b"first").unwrap();
        assert!(run(
            &home,
            "commit",
            "codex",
            remote_directory,
            false,
            ".hebbian-upload-first",
            None,
        )
        .status
        .success());
        std::fs::write(profile.join(".hebbian-upload-same"), b"first").unwrap();
        assert!(run(
            &home,
            "commit",
            "codex",
            remote_directory,
            false,
            ".hebbian-upload-same",
            None,
        )
        .status
        .success());
        std::fs::write(profile.join(".hebbian-upload-other"), b"other").unwrap();
        let conflict = run(
            &home,
            "commit",
            "codex",
            remote_directory,
            false,
            ".hebbian-upload-other",
            None,
        );
        assert!(!conflict.status.success());
        assert!(String::from_utf8_lossy(&conflict.stderr).contains("remote_credential_conflict"));
        assert_eq!(std::fs::read(profile.join("auth.json")).unwrap(), b"first");
        assert_eq!(
            std::fs::read(other_profile.join("auth.json")).unwrap(),
            b"other-profile"
        );
        assert!(!profile.join(".hebbian-upload-other").exists());
    }

    #[test]
    fn login_refresh_and_logout_remain_profile_local() {
        let (_temp, home) = fixture("claude");
        let first_directory = ".dure/accounts/claude-first";
        let second_directory = ".dure/accounts/claude-second";
        for directory in [first_directory, second_directory] {
            assert!(run(&home, "prepare", "claude", directory, false, "", None)
                .status
                .success());
        }
        let first = home.join(first_directory).join(".credentials.json");
        let second = home.join(second_directory).join(".credentials.json");
        std::fs::write(&first, b"first-login").unwrap();
        std::fs::write(&second, b"second-login").unwrap();
        for directory in [first_directory, second_directory] {
            assert!(run(&home, "prepare", "claude", directory, true, "", None)
                .status
                .success());
        }

        std::fs::write(&first, b"first-refreshed").unwrap();
        assert_eq!(std::fs::read(&second).unwrap(), b"second-login");
        std::fs::remove_file(&first).unwrap();

        let first_logout = run(&home, "prepare", "claude", first_directory, true, "", None);
        assert!(!first_logout.status.success());
        assert!(
            String::from_utf8_lossy(&first_logout.stderr).contains("remote_credential_unavailable")
        );
        assert!(
            run(&home, "prepare", "claude", second_directory, true, "", None,)
                .status
                .success()
        );
        assert_eq!(std::fs::read(&second).unwrap(), b"second-login");
    }

    #[test]
    fn retry_finishes_a_credential_publish_interrupted_after_atomic_link() {
        let (_temp, home) = fixture("codex");
        let profile = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join(".hebbian-upload-crash"), b"credential").unwrap();
        std::fs::hard_link(
            profile.join(".hebbian-upload-crash"),
            profile.join("auth.json"),
        )
        .unwrap();

        let retry = run(
            &home,
            "prepare",
            "codex",
            ".dure/accounts/codex-work",
            true,
            "",
            None,
        );
        assert!(
            retry.status.success(),
            "{}",
            String::from_utf8_lossy(&retry.stderr)
        );
        assert!(!profile.join(".hebbian-upload-crash").exists());
        assert_eq!(
            std::fs::metadata(profile.join("auth.json"))
                .unwrap()
                .nlink(),
            1
        );
    }

    #[test]
    fn rejects_paths_outside_the_provider_account_root_before_building_shell() {
        for path in [
            ".dure/accounts/claude-work",
            ".dure/accounts/codex-work/extra",
            ".dure/accounts/codex-..",
            ".dure/accounts/codex-../outside",
            "/tmp/codex-work",
        ] {
            assert!(overlay_command("prepare", "codex", path, false, "", None).is_err());
        }
        assert!(overlay_command(
            "commit",
            "codex",
            ".dure/accounts/codex-work",
            false,
            ".hebbian-upload-good/../../outside",
            None,
        )
        .is_err());
    }
}
