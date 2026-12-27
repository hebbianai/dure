// Run node scripts/check-architecture-fitness.mjs --print-refusals for the
// current list. Regenerate both sides with the same reader, so deleting a
// refusal lowers the ceiling immediately, including in the merge queue.
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { withoutLocalGitOverrides } from "./git-environment.mjs";

const paths = [
  "crates/*/src/*.rs", "hmux/crates/*/src/*.rs", "src-tauri/src/*.rs",
  "mobile/src-tauri/src/*.rs", "cli/dure.mjs", "cli/lib/*.mjs",
  "crates/dure-app/control-plane/provider-drivers/*.mjs",
  "src/*.ts", "src/*.tsx", "mobile/src/*.ts", "mobile/src/*.tsx",
  ":!*/tests/*", ":!*/test/*", ":!*/fixtures/*", ":!*/qa/*", ":!*/generated/*",
  ":!*_tests/*", ":!*_tests.rs", ":!*/tests.rs", ":!*.test.*", ":!*.spec.*",
];

// These are review questions, never permission to retry or proof that a
// request ran. The same spelling can be returned before and after a write.
const endings = {
  outcome: "outcome_unknown|submit_unknown|submission_unknown|unconfirmed|uncertain|commit_stale|receipt_timeout|spawn_payload_invalid|state_unchanged",
  ambiguous: "ambiguous",
  harm: "host_keys?_changed|writer_conflict|capacity_exceeded|pin_mismatch|target_refused|untrusted|denied|unsafe",
  changed: "changed|stale|mismatch|superseded|replaced|expired|conflict",
  unchecked: "unverified|unknown|unavailable|timeout|timed_out|not_ready|invalid|refused|rejected",
};
const groups = Object.entries(endings).map(([kind, pattern]) =>
  [kind, new RegExp("(?:^|_)(?:" + pattern + ")$")],
);
const literal = "([a-z][a-z0-9_]*_(" + Object.values(endings).join("|") + ")|not_ready)";
const quoted = "[\"'\x60]" + literal + "[\"'\x60]";

// Recognize producers, including stable constants, error conversions and
// enum-to-code arms. A consumer comparing a code or translating it adds none.
const producers = [
  /\b(?:Err|ok_or|fail|failure|failed|conflict|invalid|refusal|refuse|reject|error|errorReport|typed_error|new \w*(?:Error|Failure))\s*\([^(){};]*$/,
  /\b(?:Err\(|(?:map_err|ok_or_else)\(\|[^|]*\|\s*)\w+\(\s*$/,
  /\b\w*(?:Error|Failure)(?:V\d+)?::\w+\([^(){};]*$/,
  /\b(?:ok_or_else|map_err)\(\|[^|]*\|\s*$/,
  /\b(?:error|code|error_code|reason|errorCode)"?\s*:\s*(?:Some\()?\s*$/,
  /(?:\.code|\b(?:let|const) (?:code|reason))\s*=\s*$/,
  /\bconst [A-Z][A-Z0-9_]*_(?:CODE|ERROR|FAILURE|REFUSAL|UNAVAILABLE|INVALID|MISMATCH|CONFLICT|UNCONFIRMED|UNCERTAIN|UNTRUSTED|UNSAFE|AMBIGUOUS)(?:: [^=]+)?\s*=\s*$/,
  /(?:[A-Z]\w*(?:::\w+)?(?: \{[^;=]*\}|\([^)]*\))?|\}|_)\s*=>\s*\{?\s*$/,
  /\breturn\s+$/,
];
const note = /^\s*\/\/ Refusal harm \((data|access|repeat|capacity)\): (\S[^\n]*)$/m;
const falseMatch = (code) => "// Not a refusal: " + code;

function* origins(path, text) {
  // Preserve source locations when ignoring fixtures and documentation.
  const blank = (body) => body.replace(/[^\n]/g, "");
  const source = text
    .replace(/^[ \t]*\/\*[^]*?\*\//gm, blank)
    .replace(/^#\[cfg\((?:test|all\(test, [^\]]*\))\)\]\s*mod \w+\s*\{[^]*?^}/gm, blank);
  const lines = source.split(/\r?\n/);
  const pattern = new RegExp(quoted, "g");
  for (const [i, line] of lines.entries()) {
    if (/^\s*(?:\/\/|\/\*|\*)/.test(line)) continue;
    for (const match of line.matchAll(pattern)) {
      const code = match[0].slice(1, -1);
      // A single occurrence can be an event while another is a real stop.
      if (lines[i - 1]?.trim() === falseMatch(code)) continue;
      const prefix = line.slice(0, match.index);
      const before = [...lines.slice(Math.max(0, i - 3), i), prefix].join("\n");
      const context = before.split(/[;}]\s*\n/).at(-1);
      const expression = context.replace(/^[ \t]*\/\/.*$/gm, "");
      // A match on an existing wire code can just give it a local name.
      if (prefix.includes("//") || /"\w+"\)?\s*=>[^,;]*$/.test(expression)) continue;
      if (!producers.some((test) => test.test(expression))) continue;
      const harm = note.exec(context)?.[0].trim();
      const kind = /::after\(\s*$/.test(expression)
        ? "outcome"
        : groups.find(([, ending]) => ending.test(code))[0];
      yield { code, kind, harm, at: path + ":" + (i + 1) };
    }
  }
}

function git(root, args, input) {
  const result = spawnSync("git", args, {
    cwd: root, input, env: withoutLocalGitOverrides(), maxBuffer: 64 * 1024 * 1024,
  });
  // git grep exits 1 for no matches, even when Git also wrote a warning.
  if (args[0] === "grep" && result.status === 1 && !result.stdout.length) return result.stdout;
  if (result.status !== 0) throw result.error ?? new Error(result.stderr.toString());
  return result.stdout;
}

// Only read tracked product files containing a candidate. One batch for
// the comparison commit, even if a file moved or disappeared in the PR.
function* sources(root, sha) {
  const names = git(root, ["grep", "--threads=2", "-lzE", quoted, ...(sha ? [sha] : []), "--", ...paths])
    .toString().split("\0").filter(Boolean);
  if (!sha) {
    for (const path of names) yield [path, readFileSync(join(root, path), "utf8")];
    return;
  }
  if (names.length === 0) return;
  const batch = git(root, ["cat-file", "--batch", "-z"], names.join("\0") + "\0");
  let start = 0;
  for (const name of names) {
    const end = batch.indexOf(10, start);
    const header = / blob (\d+)$/.exec(batch.toString("utf8", start, end));
    if (!header) throw new Error("Cannot read refusal source " + name);
    start = end + 1 + Number(header[1]);
    yield [name.slice(sha.length + 1), batch.toString("utf8", end + 1, start)];
    start += 1;
  }
}

export function refusalInventory(root, sha, seen = []) {
  const rows = new Map();
  for (const [path, source] of sources(root, sha)) {
    for (const { code, kind, harm, at } of origins(path, source)) {
      const row = rows.get(code) ?? { code, kind, sites: [] };
      row.sites.push(at);
      if (harm) row.harm = harm;
      if (kind === "outcome") row.kind = kind;
      rows.set(code, row);
    }
  }
  const first = new Map([...new Set(seen)].map((code, index) => [code, index]));
  const rank = (code) => first.get(code) ?? first.size;
  return [...rows.values()].sort((a, b) =>
    rank(a.code) - rank(b.code) || (a.code < b.code ? -1 : a.code > b.code ? 1 : 0));
}

export function refusalGrowthViolations(root, sha) {
  const previous = new Map(refusalInventory(root, sha).map((row) => [row.code, row]));
  const current = refusalInventory(root);
  const errors = [];
  for (const { code, harm, sites } of current) {
    const added = !previous.has(code);
    const growth = added && current.length > previous.size;
    const missingHarm = !harm && (added || previous.get(code).harm);
    if (!growth && !missingHarm) continue;
    const lines = [code + " at " + sites.join(", ")];
    if (growth) {
      lines.push("Refusal codes grew from " + previous.size + " to " + current.length +
        ". Remove a stop or reuse an existing reason (#2877).");
    }
    if (missingHarm) {
      lines.push("For a real stop, name the observed harm above its source with " +
        "// Refusal harm (data|access|repeat|capacity): <what was observed>.");
    }
    lines.push("For each false match, paste this line directly above it.", falseMatch(code));
    errors.push(lines.join("\n"));
  }
  return errors;
}
