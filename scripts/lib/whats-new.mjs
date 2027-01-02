// What changed for a person in each release, as one sentence per change, read
// from git alone (#5714): a squash merge keeps the pull request's title and
// text in its commit, and release tags say which version holds it. The app's
// build and the release page take the list from here. Collecting it never
// stops them: whatever goes wrong is one warning and no list.
import { spawnSync } from "node:child_process";
import path from "node:path";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { RELEASE_REPOSITORY } from "./public-release-contract.mjs";
import { compareVersions, isReleaseTag, parseVersion } from "./release-version.mjs";

// What the list holds at most. Somebody who was away longer sees the newest.
const DAYS = 30;
const BYTES = 256 * 1024;
/** What the update feed carries of it: every app reads that file each hour. */
export const FEED_BYTES = 64 * 1024;
const SENTENCE_LENGTH = 240;
const PAGE_ENTRIES = 20;

/** Where a person meets what a scope names. */
const PLACES = {
  work: `work agents agent chat cloud composer goals goal team messages conversations conversation conv inbox queue
    decisions attention trust secrets schedules schedule automations quick-message quick-dispatch dictation remote
    claude codex antigravity cursor grok auggie`,
  phone: "phone mobile pairing notify notifications alerts read",
  spaces: `spaces workspace terminal files browser scm sessions worktree worktrees history simulator`,
  settings: "settings accounts usage apps storage backends ssh servers providers plugins skills updates account-switch",
  commandLine: "cli run runs send send-keys claim attach computer doctor",
  // The whole app or one operating system, not one place in it.
  elsewhere: "app desktop windows macos linux ui ux i18n onboarding setup sidebar search menu-bar clipboard",
};
/** Parts nobody meets by name. A change there says what it means to a person
 * in an author's line, or stays out. */
const INNER = `backend backend-client browser-engine build ci client-link client-outbox contributors control-plane deps dev
  dev-launch diagnostics docs forge frontend gateway hmux hmux-client hmux-runtime hook hooks hub hub-client hub-protocol
  lifecycle main nightly orchestration packaging perf persistence phone-hub platform private-files profiles
  provider-profile push push-service qa recovery relay release remove repo runtime sampler scripts security sqlite store
  test tests transcript`;

const words = (text) => text.trim().split(/\s+/);
const AREA_OF = new Map(Object.entries(PLACES).flatMap(([area, scopes]) => words(scopes).map((scope) => [scope, area])));
const INNER_SCOPES = new Set(words(INNER));

const DEVELOPER_FILE = [
  /^(?:mobile|docs|design|scripts|tools|\.github)\//,
  /\.mdx?$/,
  /(?:^|\/)(?:tests?|testdata|test-vectors|__tests__|__fixtures__|fixtures)\//,
  /[._-]tests?\.[^/]+$/,
  /(?:^|\/)tests?\.rs$/,
];

/** The area of `scope`, null when it names only inner parts. */
function areaOf(scope) {
  const scopes = scope.toLowerCase().split(/[\s,&/]+/).filter((name) => name && !INNER_SCOPES.has(name));
  if (scope.trim() && !scopes.length) return null;
  return scopes.map((name) => AREA_OF.get(name)).find(Boolean) ?? "elsewhere";
}

/** A title's type, scope and sentence. A place people know stands for both. */
function readTitle(title) {
  const typed = /^([a-z]+)(?:\(([^)]*)\))?!?:\s+(.+)$/.exec(title);
  if (typed) return { type: typed[1], scope: typed[2] ?? "", text: typed[3] };
  const placed = /^([A-Z][\w &/,-]*):\s+(.+)$/.exec(title);
  const area = placed && areaOf(placed[1]);
  return area && area !== "elsewhere" ? { type: "feat", scope: placed[1], text: placed[2] } : { scope: "", text: title };
}

const LEFT_OUT = /^\W*none\W*$/i;
/** A heading, a list, a quote, code, a `Name:` line or a link to an issue. */
const OTHER_LINE = /^\s*(?:[#>|`~]|[-*+]\s|\*\*|\d+[.)]\s|[A-Z][\w'’ -]{0,40}:(?:\s|$)|(?:refs|closes|fixes|resolves)\s+\S*#\d)/i;

/** What the author wrote after "What's new:", or undefined. */
function authorLine(body) {
  const lines = body
    .replace(/\r/g, "")
    .replace(/<!--[\s\S]*?(?:-->|$)/g, "")
    .replace(/^\s*(```|~~~)[\s\S]*?(?:^\s*\1|(?![\s\S]))/gm, "")
    .split("\n");
  const first = lines.findIndex((line) => /^[*_]*What['’]s new:[*_]*\s*[^\s<]/i.test(line));
  if (first < 0) return;
  let text = lines[first].replace(/^[^:]*:[*_]*\s*/, "").trim();
  // The author or GitHub may have wrapped it: it goes on until the sentence
  // ends, or something else begins.
  for (let at = first + 1; lines[at]?.trim() && !/[.!?][*_`"')]*$/.test(text) && !LEFT_OUT.test(text) && !OTHER_LINE.test(lines[at]); at += 1)
    text += ` ${lines[at].trim()}`;
  return text;
}

/** One plain line, without issue and pull request numbers. */
function sentence(text) {
  // Cut first: the patterns take long on a very long line.
  const plain = text
    .slice(0, SENTENCE_LENGTH * 4)
    .replace(/[\p{Cc}\p{Cf}\s]+/gu, " ")
    .replace(/\s*\([^()]*#\d+[^()]*\)/g, "")
    .replace(/(?:(?:^|\s+)(?:and|before|after|since|from|see|in|of|for|with))*(?:^|\s+)#\d+\b/gi, "")
    .trim()
    .replace(/([^.])\.$/, "$1");
  // A cut can leave half of a character behind, such as an emoji.
  const cut = (plain.length > SENTENCE_LENGTH ? plain.slice(0, SENTENCE_LENGTH - 1) : plain).replace(/\p{Cs}/gu, "").trimEnd();
  const short = plain.length > SENTENCE_LENGTH ? `${cut}…` : cut;
  // A name such as iPhone or macOS keeps its own spelling.
  return /^[a-z]+[A-Z]/.test(short) ? short : short.replace(/^./u, (letter) => letter.toUpperCase());
}

/** The entry a commit gives, or the first rule that leaves it out. */
function readChange({ title, body, files }, version) {
  const number = /\(#(\d+)\)\s*$/.exec(title);
  const { type, scope, text } = readTitle(title);
  const said = authorLine(body);
  if (said !== undefined) {
    if (LEFT_OUT.test(said)) return { out: "author" };
  } else {
    if (!["feat", "fix"].includes(type)) return { out: "type" };
    if (files.every((file) => DEVELOPER_FILE.some((pattern) => pattern.test(file)))) return { out: "files" };
    if (!areaOf(scope)) return { out: "scope" };
  }
  const words = sentence(said ?? text);
  if (!number || !words) return { out: "no pull request" };
  return {
    entry: {
      version,
      pr: Number(number[1]),
      area: areaOf(scope) ?? "elsewhere",
      text: words,
    },
  };
}

const withoutNumber = (title) => title.replace(/\s*\(#\d+\)\s*$/, "").trim();

/** Which change a commit takes back, or null. */
function revertOf({ title, body }) {
  const quoted = /^Revert "(.+)"/i.exec(title)?.[1];
  const shas = [...body.matchAll(/^This reverts commit ([0-9a-f]{7,40})\b/gm)].map((match) => match[1]);
  const numbers = [/^Revert #(\d+)/i.exec(title), /^Reverts \S*#(\d+)/m.exec(body)].flatMap((match) => (match ? [match[1]] : []));
  if (!quoted && !shas.length && !numbers.length) return null;
  return (change) =>
    shas.some((sha) => change.sha.startsWith(sha)) ||
    (quoted !== undefined && withoutNumber(change.title) === withoutNumber(quoted)) ||
    numbers.some((number) => change.title.endsWith(`(#${number})`));
}

/** Every change on main up to `head`, newest first, each with its version and
 * either its `entry` or the rule in `out` that leaves it out. Throws when the
 * history can't tell. */
export function readWhatsNewHistory({ cwd, env = process.env, head = "HEAD", version, days = DAYS }) {
  parseVersion(version);
  const git = (...argv) => {
    const result = spawnSync("git", ["-c", "core.quotePath=false", ...argv], {
      cwd, env: withoutLocalGitOverrides(env), encoding: "utf8", maxBuffer: 256 * 1024 * 1024, timeout: 60_000,
    });
    if (result.status === 0) return result.stdout;
    throw new Error(result.error?.message ?? `git ${argv[0]}: ${result.stderr.trim()}`);
  };
  if (git("rev-parse", "--is-shallow-repository").trim() !== "false") throw new Error("this clone is shallow");
  // A release's commit sits beside main and has main's commit as its parent.
  // Two tags of one source: the first one holds its changes.
  const releases = new Map();
  let earlier = false;
  for (const line of git("for-each-ref", "refs/tags/v*", "--format=%(refname:strip=2) %(objectname) %(parent)").split("\n")) {
    const [tag, ...commits] = line.split(" ");
    const tagged = tag.slice(1);
    if (!isReleaseTag(tag) || compareVersions(tagged, version) > 0) continue;
    if (tagged !== version) earlier = true;
    for (const sha of commits.slice(0, 2))
      if (!releases.has(sha) || compareVersions(tagged, releases.get(sha)) < 0) releases.set(sha, tagged);
  }
  if (!earlier) throw new Error(`there is no earlier release tag than ${version}`);

  const since = Number(git("log", "-1", "--no-show-signature", "--format=%ct", head, "--")) - days * 86_400;
  const fields = git(
    "log", "--first-parent", "--diff-merges=first-parent", "--no-renames", "--no-show-signature", "--name-only",
    `--since=${since}`, "--format=%x00%H%n%B%x00", head, "--",
  ).split("\0");
  const changes = [];
  const reverts = [];
  let current = version;
  for (let at = 1; at + 1 < fields.length; at += 2) {
    const [sha, title, ...body] = fields[at].split("\n");
    const commit = { sha, title, body: body.join("\n"), files: fields[at + 1].split("\n").filter(Boolean) };
    const released = releases.get(sha);
    if (released && compareVersions(released, current) < 0) current = released;
    const change = { title, version: current, ...readChange(commit, current) };
    changes.push(change);
    const taken = reverts.find((revert) => revert.takes(commit));
    if (taken) {
      // A revert that was itself taken back no longer takes anything back.
      change.out = "reverted";
      if (taken.change.version === current) taken.change.out = "reverted";
      continue;
    }
    const takes = revertOf(commit);
    if (takes) reverts.push({ takes, change });
  }
  return changes;
}

/** The entries a person reads, newest first and bounded. Never throws. */
export function collectWhatsNew({ bytes = BYTES, log = console.warn, ...source }) {
  try {
    const entries = [];
    let size = 2;
    for (const { entry, out } of readWhatsNewHistory(source)) {
      if (out) continue;
      size += Buffer.byteLength(JSON.stringify(entry)) + 1;
      if (size > bytes) break;
      entries.push(entry);
    }
    return entries;
  } catch (error) {
    log(`What's new: no list, ${error instanceof Error ? error.message : error}`);
    return [];
  }
}

/** Whether a feed may carry `value`. Only what every reader needs: an earlier
 * or later release may know other areas and fields, and its feed must stay
 * readable. Half a character makes the whole file unreadable for the app. */
export function isWhatsNewList(value) {
  return Array.isArray(value) && value.every((entry) =>
    typeof entry?.version === "string" && Number.isSafeInteger(entry.pr) &&
    typeof entry.area === "string" && typeof entry.text === "string" && entry.text.isWellFormed());
}

/** Fills the app's empty list, src/lib/updates/whatsNewEntries.ts, while a
 * build reads it. Nothing is written, so the checkout stays clean. */
export function whatsNewPlugin({ root, version, env = process.env, log }) {
  const file = path.join(root, "src/lib/updates/whatsNewEntries.ts").replaceAll("\\", "/");
  return {
    name: "dure-whats-new",
    apply: "build",
    enforce: "pre",
    load(id) {
      if (id.replaceAll("\\", "/") !== file) return;
      const entries = collectWhatsNew({ cwd: root, env, version, log });
      if (entries.length) return `export const whatsNewEntries = ${JSON.stringify(entries)};\n`;
    },
  };
}

const JOINER = "\u2060";

/** `text` as GitHub shows it, letter by letter: no Markdown or HTML, and an
 * invisible joiner where GitHub would find a name, an address, a commit or a
 * number to link. */
function literal(text) {
  return text
    .replace(/[@#](?=\w)|:(?=\/\/)|\bwww(?=\.)|\bGH-(?=\d)/gi, `$&${JOINER}`)
    .replace(/\b[0-9a-f]{7,40}\b/gi, (sha) => sha.replace(/.{6}/g, `$&${JOINER}`))
    .replace(/[\\`*_[\]<>&~|!$#]/g, "\\$&")
    .replace(/^(\d+)([.)])|^([-+=])/, (_, number, mark, bullet) => (bullet ? `\\${bullet}` : `${number}\\${mark}`));
}

/** The release page's list of `entries`, newest first, or "". */
export function releasePageLines(entries) {
  const lines = entries
    .slice(0, PAGE_ENTRIES)
    .map(({ pr, text }) => `- ${literal(text.replace(/\s+/g, " "))} ([#${pr}](https://github.com/${RELEASE_REPOSITORY}/pull/${pr}))\n`);
  const more = entries.length - lines.length;
  return lines.join("") + (more > 0 ? `- And ${more} more ${more === 1 ? "change" : "changes"}\n` : "");
}
