// Which worktrees on a server have uncommitted work, for `dure backend remove`.
// Removing a backend touches none of them, but the agents that worked there are
// gone afterwards, so the plan names what nobody has committed. The backend
// knows its projects and their worktrees; Git is then asked on the server in each
// one. It writes nothing, fetches nothing and runs no program that a repository's
// settings name. A worktree that can't be read, that isn't where it should be, or
// that the time didn't reach, is named as that: it is never left out.

import { hostText } from "./backend-install-host.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";

/** How long the server may look. What it hasn't reached by then is named. */
const WORKTREES_TIME_SECONDS = 20;
/** The longest one worktree may take of that. */
const ONE_WORKTREE_SECONDS = 5;
/** For the connection and the last answer, beside the server's own limit. */
const ANSWER_MS = 10_000;
const MAX_ANSWER_BYTES = 512 * 1024;
/** `storage.inspect` with no time to measure in: it names every checkout of the
 * backend's projects, and reads the size of none. */
const LISTING = Object.freeze({
  operation: "storage.inspect",
  body: { schemaVersion: 1, timeLimitMs: 0 },
  requiredCapabilities: ["storage.v1", "storage.time_limit.v1"],
});
const LISTING_OPTIONS = Object.freeze({ deadlineMs: 10_000, maxResponseBytes: 2 * 1024 * 1024 });

const quoted = (text) => `'${text.replaceAll("'", `'\\''`)}'`;

/** The read-only script that looks from `folders`. Their names come from the
 * server and go back to it only as quoted arguments of git. */
export const worktreesScript = (folders, seconds = WORKTREES_TIME_SECONDS) => `# dure-backend-remove worktrees
set -- ${[...new Set(folders)].map(quoted).join(" ")}
for name in $(env | sed -n 's/^\\(GIT_[A-Z0-9_]*\\)=.*/\\1/p') CDPATH; do unset "$name"; done
# A clone can lack files until Git fetches them: not from here.
export GIT_ALLOW_PROTOCOL=none GIT_NO_LAZY_FETCH=1 GIT_TERMINAL_PROMPT=0
if ! command -v git >/dev/null 2>&1; then echo git=absent; echo read=all; exit 0; fi
end=$(($(date +%s) + ${seconds}))
limited() { "$@"; }
timeout 1 true >/dev/null 2>&1 && limited() { timeout ${ONE_WORKTREE_SECONDS} "$@"; }
newline='
'
tab=$(printf '\\t')
seen=$newline
say() { printf '%s=%s\\n' "$1" "$2"; }
ask() {
  folder=$1
  shift
  limited git --no-optional-locks --no-replace-objects -c core.hooksPath=/dev/null -c core.fsmonitor=false \\
    -C "$folder" "$@" </dev/null 2>/dev/null
}
# Filters are programs too. Without one, a file that only its filter would change
# back can count as changed: rather named once too often than run.
unfiltered() {
  export GIT_CONFIG_COUNT=0
  count=0
  IFS=$newline
  for key in $(ask "$1" config --name-only --get-regexp '^filter\\..*\\.(clean|smudge|process|required)$'); do
    value=
    case "$key" in *.required) value=false;; esac
    export "GIT_CONFIG_KEY_$count=$key" "GIT_CONFIG_VALUE_$count=$value"
    count=$((count + 1))
  done
  unset IFS
  export GIT_CONFIG_COUNT=$count
}
late() { [ "$(date +%s)" -ge "$end" ]; }
first() { case "$seen" in *"$newline$1$newline"*) return 1;; esac; seen="$seen$1$newline"; }
isRepository() {
  at=$1
  while :; do
    [ -e "$at/.git" ] && return 0
    case "$at" in /*/*) at=\${at%/*};; *) return 1;; esac
  done
}
# Whether something is at "$1". Where its folder is gone too, or can't be looked
# into, nobody can say: such as on a disk that isn't there now.
isGone() { [ ! -e "$1" ] && [ ! -L "$1" ] && [ -d "\${1%/*}/" ] && [ -x "\${1%/*}/" ]; }
look() {
  isGone "$1" && return 0
  first "at $1" || return 0
  if late; then say unread "$1"; return; fi
  unfiltered "$1"
  if changes=$(ask "$1" status --porcelain --untracked-files=normal --ignore-submodules=dirty --no-renames); then
    [ -z "$changes" ] || say uncommitted "$1"
  else
    say unread "$1"
    return
  fi
  # Git would look into a submodule by that one's own settings, which nobody
  # has read yet. So each is looked at by itself.
  IFS=$newline
  for within in $(submodules "$1"); do
    unset IFS
    case "$within" in /) say unread "the submodules of $1"; continue;; '"'*) say unread "a submodule of $1 with such a name"; continue;; esac
    if [ -e "$1/$within/.git" ]; then
      look "$1/$within"
    elif [ -d "$1/$within" ] && { [ ! -r "$1/$within" ] || [ ! -x "$1/$within" ]; }; then
      say unread "$1/$within"
    fi
  done
  unset IFS
}
# The submodules of "$1", a line for each, or "/" when Git can't list them. One
# with a quote, a tab or a line break in its name stands in quotes.
submodules() {
  { ask "$1" -c core.quotePath=false ls-files --stage || echo failed; } |
    sed -n -e "s/^160000 [0-9a-f]* [0-3]$tab//p" -e 's/^failed$/\\//p'
}
set -f
for from; do
  case "$from" in /*) ;; *) continue;; esac
  case "$from" in *"$newline"*) first "broken" && say unread "a folder with a line break in its name"; continue;; esac
  # One of a repository that was looked through already.
  case "$seen" in *"\${newline}at $from$newline"*) continue;; esac
  isGone "$from" && continue
  if [ ! -e "$from" ] || late; then first "at $from" && say unread "$from"; continue; fi
  if ! common=$(ask "$from" rev-parse --git-common-dir); then
    { isRepository "$from" || [ ! -r "$from" ] || [ ! -x "$from" ]; } && first "at $from" && say unread "$from"
    continue
  fi
  case "$common" in /*) ;; *) common=$(cd "$from" 2>/dev/null && cd "$common" 2>/dev/null && pwd -P);; esac
  first "repository $common" || continue
  if ! list=$(ask "$from" worktree list --porcelain); then say unread "$from"; continue; fi
  # With its Git folder elsewhere, the list names that folder for the worktree.
  if top=$(ask "$from" rev-parse --show-toplevel) && [ -n "$top" ]; then look "$top"; fi
  worktree=
  IFS=$newline
  for line in $list "worktree "; do
    case "$line" in
      "worktree "*) [ -z "$worktree" ] || [ "$worktree" = "$common" ] || look "$worktree"; worktree=\${line#worktree };;
      bare) worktree=;;
      HEAD\\ *|branch\\ *|detached|locked*|prunable*) ;;
      *) first "broken" && say unread "a worktree with a line break in its name"; worktree=;;
    esac
  done
  unset IFS
done
echo read=all
`;

/** The script's answers: the worktrees with uncommitted work, and those it
 * couldn't say it of. Null when git isn't there or the answer was cut short. */
export function parseWorktrees(stdout) {
  const lines = stdout.toString("utf8").split("\n");
  if (!lines.includes("read=all") || lines.includes("git=absent")) return null;
  const all = (key) =>
    lines.filter((line) => line.startsWith(`${key}=`)).map((line) => hostText(line.slice(key.length + 1)));
  return { uncommitted: all("uncommitted"), unread: all("unread") };
}

/** The checkouts of every project the backend has, and the projects whose
 * repository it can't read. Null when it can't list them. */
async function projectCheckouts({ profile, request }) {
  if (!LISTING.requiredCapabilities.every((name) => profile.expected.capabilities.includes(name))) return null;
  try {
    const { result } = await request(profile, LISTING, LISTING_OPTIONS);
    if (result?.schemaVersion !== 1 || !Array.isArray(result.repositories)) return null;
    const folders = [];
    const unread = [];
    for (const { projects, storage } of result.repositories) {
      if (storage) folders.push(...[...storage.checkouts, ...(storage.unmeasured ?? [])].map(({ path }) => path));
      else unread.push(`project ${projects.map(({ displayName }) => hostText(displayName)).join(", ")}`);
    }
    return folders.every((path) => typeof path === "string") ? { folders, unread } : null;
  } catch {
    return null;
  }
}

/**
 * The worktrees with uncommitted work on the server behind `host`: those of the
 * backend's projects, and of the repositories its agents work in now, whose
 * folders are `cwds`. Null when Dure couldn't look.
 */
export async function worktreesWithWork(host, backend, cwds) {
  const projects = await projectCheckouts(backend);
  if (projects === null) return null;
  const folders = [...projects.folders, ...cwds];
  const exchange = await host.run(SSH_STDIN_SHELL, Buffer.from(worktreesScript(folders), "utf8"), {
    deadlineMs: WORKTREES_TIME_SECONDS * 1000 + ONE_WORKTREE_SECONDS * 1000 + ANSWER_MS,
    maxResponseBytes: MAX_ANSWER_BYTES,
  });
  const found = exchange?.kind === "success" ? parseWorktrees(exchange.stdout) : null;
  return found && { ...found, unread: [...found.unread, ...projects.unread] };
}
