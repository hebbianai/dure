// Dure's MCP server in a person's Codex config. An install marks its table with
// a comment before and one after it, but the marks don't say what is Dure's.
// Codex keeps the comment at the end of a file last, so a server the person adds
// later lands between them, and releases up to 0.150 drop the comment before a
// table whenever they save one. Dure's are only the marks, its own table, known
// by its name and by its first mark or what it starts, and the tables below
// that, which hold what the person allowed for its tools. Every other line stays
// as it is.
import { tomlStatements } from "./toml-statements.mjs";

const CODEX_BLOCK_BEGIN = "# BEGIN DURE ORCHESTRATION MCP";
const CODEX_BLOCK_END = "# END DURE ORCHESTRATION MCP";
const DIGEST = /^# digest: [0-9a-f]{64}$/;
/** The keys of its table that Dure writes. */
const OWN_KEYS = new Set(["command", "args", "env_vars"]);
const isServerPath = ([group, name]) => group === "mcp_servers" && name === "dure-orchestration";

/** The environment Codex passes on to the server. */
const FORWARDED = [
  "TYPESAFE_API_KEY",
  "DURE_HOME",
  "DURE_APP_CHANNEL",
  "HEBBIAN_APP_CHANNEL",
  "DURE_BACKEND_PROFILE",
  "DURE_ORCHESTRATION_HOME",
  "DURE_ORCHESTRATION_ENDPOINT",
  "DURE_ORCHESTRATION_AUTHORIZATION",
  "DURE_ORCHESTRATION_PARTICIPANT",
  "DURE_ORCHESTRATION_ENDPOINT_REF",
  "DURE_ORCHESTRATION_SESSION_IDENTITY",
  "DURE_ORCHESTRATION_GENERATION",
  "DURE_ORCHESTRATION_CHECKPOINT",
  "HMUX_SESSION_ID",
  "HMUX_WORKSPACE_ID",
  "HMUX_RUNNER_PRINCIPAL",
  "HMUX_RUNNER_INSTANCE",
  "HMUX_CHANNEL_EPOCH",
  "HMUX_HOST_INSTANCE_ID",
  "HMUX_TERMINAL_EPOCH",
];

/** Dure's server as it goes into a config, between its marks. */
export function renderCodexBlock({ command, args, digest }) {
  const list = (values) => `[${values.map((value) => JSON.stringify(value)).join(", ")}]`;
  return [
    CODEX_BLOCK_BEGIN,
    `# digest: ${digest}`,
    "[mcp_servers.dure-orchestration]",
    `command = ${JSON.stringify(command)}`,
    `args = ${list(args)}`,
    `env_vars = ${list(FORWARDED)}`,
    CODEX_BLOCK_END,
  ].join("\n");
}

/** Where Dure's lines are in `content`. `isDureEntry` says whether a server
 * entry starts Dure's own program. */
function find(content, isDureEntry) {
  const { tables, comments } = tomlStatements(content);
  const named = tables.filter(({ path }) => isServerPath(path));
  const server = named.find(({ path }) => path.length === 2);
  const marks = comments.filter(
    ({ text }, index) =>
      text === CODEX_BLOCK_BEGIN ||
      text === CODEX_BLOCK_END ||
      (DIGEST.test(text) && comments[index - 1]?.text === CODEX_BLOCK_BEGIN),
  );
  const isMarked = marks.some(({ text, start }) => {
    const next = tables.find((table) => table.start > start);
    return text === CODEX_BLOCK_BEGIN && next !== undefined && next === server && start >= tables[tables.indexOf(next) - 1].end;
  });
  const value = (key) => server?.statements.find(({ path }) => path.length === 1 && path[0] === key)?.value;
  return {
    server,
    below: named.filter((table) => table !== server),
    marks,
    comments,
    isDures:
      isMarked || (server !== undefined && isDureEntry({ type: "stdio", command: value("command"), args: value("args") })),
    // A person can also write a server as keys of a table above its own.
    isSetByKeys: tables.some(
      ({ path, statements }) => !isServerPath(path) && statements.some((set) => isServerPath([...path, ...set.path])),
    ),
  };
}

const textOf = (content, pieces) =>
  [...pieces].sort((a, b) => a.start - b.start).map(({ start, end }) => content.slice(start, end)).join("");

/** `content` without `pieces`, whole lines each, and without the blank lines
 * that would double up where one was. */
function without(content, pieces) {
  let rest = content;
  for (const { start, end } of [...pieces].sort((a, b) => b.start - a.start)) {
    const before = rest.slice(0, start);
    const after = rest.slice(end);
    rest = before + (/(?:^|\n)[ \t]*\r?\n$/.test(before) || before === "" ? after.replace(/^(?:[ \t]*\r?\n)+/, "") : after);
  }
  return rest;
}

/** Whether Dure's server is in `content` as `block` has it, whatever the person
 * set beside it. */
export function hasCodexBlock(content, block, isDureEntry) {
  const { server, marks, isDures } = find(content, isDureEntry);
  if (!isDures || server.statements.length === 0) return false;
  if (!marks.some(({ text, start }) => text === CODEX_BLOCK_END && start > server.start)) return false;
  const own = server.statements.filter(({ path }) => path.length === 1 && OWN_KEYS.has(path[0]));
  const header = { start: server.start, end: server.statements[0].start };
  const before = marks.filter(({ start }) => start < server.start);
  return textOf(content, [...before, header, ...own]) === block.slice(0, -CODEX_BLOCK_END.length);
}

/**
 * `content` with `block` as Dure's server at its end. What the person set in
 * the server's table or allowed for its tools stays in the block; every other
 * line stays in front of it. Returns null when the name is another server's.
 */
export function withCodexBlock(content, block, isDureEntry) {
  const { server, below, marks, comments, isDures, isSetByKeys } = find(content, isDureEntry);
  if ((server && !isDures) || isSetByKeys) return null;
  const inServer = ({ start }) => server && start > server.start && start < server.end;
  const set = [
    ...(server?.statements ?? []).filter(({ path }) => path.length > 1 || !OWN_KEYS.has(path[0])),
    ...comments.filter((comment) => inServer(comment) && !marks.includes(comment)),
  ];
  const allowed = below.map((table) => `\n${endLine(textOf(content, [table]))}`).join("");
  const own = `${block.slice(0, -CODEX_BLOCK_END.length)}${endLine(textOf(content, set))}${allowed}${CODEX_BLOCK_END}\n`;
  const rest = without(content, [...marks.filter((mark) => !inServer(mark)), ...(server ? [server] : []), ...below]).trimEnd();
  return rest ? `${rest}\n\n${own}` : own;
}

/** `content` without Dure's server, or `content` itself when it has none. Codex
 * refuses to start with a tool's table whose server is gone, so those go too. */
export function withoutCodexBlock(content, isDureEntry) {
  const { server, below, marks, isDures } = find(content, isDureEntry);
  const pieces = isDures ? [server, ...below, ...marks.filter(({ start }) => start < server.start || start >= server.end)] : marks;
  if (pieces.length === 0) return content;
  const rest = without(content, pieces).trimEnd();
  return rest ? `${rest}\n` : "";
}

const endLine = (text) => (text === "" || text.endsWith("\n") ? text : `${text}\n`);
