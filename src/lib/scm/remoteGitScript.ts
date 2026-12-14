// The POSIX `sh` pieces that the remote git reads share, and a reader for the
// framing they print. A read on an SSH Host is one script per round trip;
// these pieces keep its git the same git the local reader runs
// (`crates/dure-app/source-control/src/reader.rs`), and its diff in the local
// diff's shape (`src-tauri/src/diff_index.rs`). Values reach a script only as
// its positional arguments, never spliced into its body.

import { shellQuote } from "@/lib/platform/shell";

/**
 * Enters the directory in `$1` and defines `g`, git hardened like the local
 * reader. The local reader's own refusals go to stderr as the `git_read:<code>`
 * tokens the screens translate (`src/lib/scm/diff/gitReadFailure.ts`).
 *
 * `g` forces hooks, `diff.external`, the pager, the ask-pass helpers and
 * signature display off on the command line, which beats `.git/config`. An
 * fsmonitor hook command is forced off too; git's own fsmonitor daemon stays
 * where the repository turned it on. The inherited `GIT_*` environment, which
 * could re-enable any of them or point git at another repository, is cleared.
 */
export const REMOTE_GIT_PRELUDE = `set -u
cd "$1" 2>/dev/null || { echo git_read:directory_missing >&2; exit 2; }
command -v git >/dev/null 2>&1 || { echo git_read:reader_missing >&2; exit 2; }
for v in $(env | sed -n 's/^\\(GIT_[A-Za-z0-9_]*\\)=.*/\\1/p'); do unset "$v"; done
unset SSH_ASKPASS
export GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_PAGER=cat
fsmonitor=core.fsmonitor=false
[ "$(git config --bool --get core.fsmonitor 2>/dev/null)" = true ] && fsmonitor=
g() {
  git --no-pager --no-optional-locks -c core.hooksPath=/dev/null \\
    -c core.alternateRefsCommand= -c core.askPass= -c core.pager=cat \\
    -c diff.external= -c log.showSignature=false \${fsmonitor:+-c "$fsmonitor"} "$@"
}
`;

/** Moves to the repository root, where every path a diff reports is
 * relative to and where intent-to-add sees every untracked file, and keeps it
 * in `root`. A directory in no repository is `git_read:not_versioned`. */
export const REMOTE_GIT_ROOT = `root=$(g rev-parse --show-toplevel 2>/dev/null) || { echo git_read:not_versioned >&2; exit 2; }
[ -n "$root" ] || { echo git_read:not_versioned >&2; exit 2; }
cd "$root" || exit 2
`;

/** Sets `base` to the branch the worktree forked from: origin's HEAD, then
 * origin/main, origin/master, main and master, as the local reader asks. */
export const REMOTE_GIT_BASE_REF = `base=$(g symbolic-ref --quiet refs/remotes/origin/HEAD 2>/dev/null || true)
base=\${base#refs/remotes/}
if [ -z "$base" ]; then
  for c in origin/main origin/master main master; do
    if g rev-parse --verify --quiet "$c^{commit}" >/dev/null 2>&1; then
      base=$c
      break
    fi
  done
fi
if [ -z "$base" ]; then
  echo 'Could not find a base branch (origin/HEAD, main, and master are all missing)' >&2
  exit 3
fi
`;

/**
 * Points git at a private copy of the index in which untracked files are
 * intent-to-add, so a diff shows them without the real index being written,
 * and defines `section <name> <diff arguments>`. A section prints one
 * NUL-delimited diff answer as `@<name> <token count>` followed by that many
 * NUL-terminated tokens, so no sentinel can collide with a path; the count is
 * taken in the C locale, where a path that is not valid UTF-8 is still bytes.
 * The diff keeps the local diff's patch-header shape whatever the owner
 * configured.
 */
export const REMOTE_GIT_PRIVATE_INDEX = `tmp=$(mktemp) || exit 6
out=$(mktemp) || exit 6
trap 'rm -f "$tmp" "$out"' EXIT
idx=$(g rev-parse --git-path index)
cp "$idx" "$tmp" 2>/dev/null || rm -f "$tmp"
export GIT_INDEX_FILE="$tmp"
g add --intent-to-add --ignore-errors -- . >/dev/null 2>&1 || true
d() {
  g -c diff.autoRefreshIndex=false -c diff.noprefix=false \\
    -c diff.mnemonicprefix=false -c core.quotepath=false diff "$@"
}
section() {
  name=$1
  shift
  d "$@" > "$out" || return 1
  printf '@%s %s\\n' "$name" "$(LC_ALL=C tr -cd '\\000' < "$out" | wc -c)"
  cat "$out"
}
`;

/** The remote command that runs `script` with `args` as its positional
 * arguments; `name` is its `$0`, the name its errors carry. */
export function remoteGitScriptCommand(
	name: string,
	script: string,
	args: readonly string[],
): string {
	return [`sh -c ${shellQuote(script)} ${name}`, ...args.map(shellQuote)].join(
		" ",
	);
}

/** Reads a script's stdout in order: lines, NUL-framed sections and the
 * rest. Throws on a stream that ends early, so a cut answer is never read as
 * a complete one. */
export class RemoteGitOutput {
	private cursor = 0;

	constructor(private readonly text: string) {}

	get done(): boolean {
		return this.cursor >= this.text.length;
	}

	/** The next line, without its line ending. */
	line(): string {
		const end = this.text.indexOf("\n", this.cursor);
		if (end === -1) throw new Error("Incomplete remote git output");
		const line = this.text.slice(this.cursor, end).replace(/\r$/, "");
		this.cursor = end + 1;
		return line;
	}

	/** The next `count` NUL-terminated tokens. */
	tokens(count: number): string[] {
		const tokens: string[] = [];
		for (let read = 0; read < count; read += 1) {
			const nul = this.text.indexOf("\0", this.cursor);
			if (nul === -1) throw new Error("Incomplete remote git output");
			tokens.push(this.text.slice(this.cursor, nul));
			this.cursor = nul + 1;
		}
		return tokens;
	}

	/** Everything not read yet. */
	rest(): string {
		const rest = this.text.slice(this.cursor);
		this.cursor = this.text.length;
		return rest;
	}
}

/** A header line `@<name> <count>`, with the padding `wc` adds on some
 * systems. `null` when the line is not one. */
export function sectionHeader(
	line: string,
): { name: string; count: number } | null {
	const [, name, count] = /^@(\S+)[ \t]+(\d+)$/.exec(line) ?? [];
	return name === undefined || count === undefined
		? null
		: { name, count: Number.parseInt(count, 10) };
}
