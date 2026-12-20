// Dure's MCP server in a person's Codex config. An install marks its table with
// a comment before and one after it, but the marks don't say what is Dure's.
// Codex keeps the comment at the end of a file last, so a server the person adds
// later lands between them, and releases up to 0.150 drop the comment before a
// table whenever they save one. Dure's are only the marks and the lines it wrote
// in its own table, which it knows by its name and by its first mark or what it
// starts. A person can type anywhere, also inside that table and below it, so
// Dure takes out single lines, never a stretch of the file, and what it makes of
// the file is read again before anything is written.
import { tomlStatements } from "./toml-statements.mjs";

/** What both marks have in them. */
export const CODEX_MARK = "DURE ORCHESTRATION MCP";
const CODEX_BLOCK_BEGIN = `# BEGIN ${CODEX_MARK}`;
const CODEX_BLOCK_END = `# END ${CODEX_MARK}`;
const DIGEST = /^# digest: [0-9a-f]{64}$/;
/** The keys Dure writes in its own table, and the one Codex writes in a table
 * below it for a tool the person allowed. */
const OWN_KEYS = new Set(["command", "args", "env_vars"]);
const ALLOWED_KEYS = new Set(["approval_mode"]);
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

const isMark = ({ text }) => text === CODEX_BLOCK_BEGIN || text === CODEX_BLOCK_END;
const sets =
  (keys) =>
  ({ path }) =>
    path.length === 1 && keys.has(path[0]);

/** Where Dure's lines are in `content`. `isDureEntry` says whether a server
 * entry starts Dure's own program. */
function find(content, isDureEntry) {
  const { tables, comments } = tomlStatements(content);
  const named = tables.filter(({ path }) => isServerPath(path));
  const server = named.find(({ path }) => path.length === 2);
  const marks = comments.filter(
    (comment, index) =>
      isMark(comment) || (DIGEST.test(comment.text) && comments[index - 1]?.text === CODEX_BLOCK_BEGIN),
  );
  const isMarked = marks.some(({ text, start }) => {
    const next = tables.findIndex((table) => table.start > start);
    return text === CODEX_BLOCK_BEGIN && next > 0 && tables[next] === server && start >= tables[next - 1].end;
  });
  const value = (key) => server?.statements.find(sets(new Set([key])))?.value;
  return {
    tables,
    comments: comments.filter((comment) => !marks.includes(comment)),
    marks,
    server,
    below: named.filter((table) => table !== server),
    // A person can also write a server as keys of a table above its own.
    setAbove: tables
      .filter(({ path }) => !isServerPath(path))
      .flatMap(({ path, statements }) => statements.map((set) => [...path, ...set.path])),
    isDures:
      isMarked || (server !== undefined && isDureEntry({ type: "stdio", command: value("command"), args: value("args") })),
  };
}

const textOf = (content, lines) =>
  [...lines].sort((a, b) => a.start - b.start).map(({ start, end }) => endLine(content.slice(start, end))).join("");

/** `content` without `lines`, and without the blank lines that would double up
 * where one was. A line can have an `instead`. */
function without(content, lines) {
  let rest = content;
  for (const { start, end, instead } of [...lines].sort((a, b) => b.start - a.start)) {
    const before = rest.slice(0, start) + (instead ?? "");
    const after = rest.slice(end);
    rest = before + (/(?:^|\n)[ \t]*\r?\n$/.test(before) || before === "" ? after.replace(/^(?:[ \t]*\r?\n)+/, "") : after);
  }
  return rest;
}

const asComment = (text) => text.replace(/^(?=.)/gm, "# ");

/** Throws unless `after` still has what `before` has of the person's: their
 * tables and settings in the same order, every comment, and what they set in a
 * table of Dure's, there or as a comment. */
export function assertPersonsKept(before, after) {
  const persons = (content) => {
    const { tables, comments } = tomlStatements(content);
    return {
      inDures: tables
        .filter(({ path }) => isServerPath(path))
        .flatMap(({ path, statements }) => statements.filter((set) => !sets(path.length === 2 ? OWN_KEYS : ALLOWED_KEYS)(set)))
        .map((statement) => textOf(content, [statement])),
      tables: tables
        .filter(({ path }) => !isServerPath(path))
        .map(({ header, statements }) => textOf(content, [header, ...statements])),
      comments: comments.filter((comment) => !isMark(comment) && !DIGEST.test(comment.text)).map(({ text }) => text),
    };
  };
  const [old, next] = [persons(before), persons(after)];
  const left = [...next.comments];
  const hasComment = (text) => left.includes(text) && left.splice(left.indexOf(text), 1).length === 1;
  const isThere = (text) => next.inDures.includes(text) || after.includes(asComment(text));
  if (
    JSON.stringify(old.tables) !== JSON.stringify(next.tables) ||
    !old.comments.every(hasComment) ||
    !old.inDures.every(isThere)
  ) {
    throw new Error("Dure can't change its own server there without changing your other settings");
  }
  return after;
}

/** Whether Dure's server is in `content` as `block` has it, whatever the person
 * set beside it. */
export function hasCodexBlock(content, block, isDureEntry) {
  const { server, marks, isDures } = find(content, isDureEntry);
  if (!isDures || !marks.some(({ text, start }) => text === CODEX_BLOCK_END && start > server.start)) return false;
  const own = server.statements.filter(sets(OWN_KEYS));
  const before = marks.filter(({ start }) => start < server.start);
  return textOf(content, [...before, server.header, ...own]) === block.slice(0, -CODEX_BLOCK_END.length);
}

/**
 * `content` with `block` as Dure's server at its end. What the person set in
 * the server's table or allowed for its tools stays in the block, with the
 * comments on it; every other line stays in front of it. Returns null when the
 * name is another server's.
 */
export function withCodexBlock(content, block, isDureEntry) {
  const { server, below, marks, comments, isDures, setAbove } = find(content, isDureEntry);
  if ((server && !isDures) || setAbove.some(isServerPath)) return null;
  // No table can add to every server written as one value.
  if (setAbove.some((path) => path.length === 1 && path[0] === "mcp_servers")) {
    throw new Error("mcp_servers is one value there; write each server as its own [mcp_servers.<name>] table first");
  }
  const withComments = (table, statements) => [
    ...statements,
    ...comments.filter(({ start }) => {
      const about = start > table.start && table.statements.find((statement) => statement.start > start);
      return statements.includes(about);
    }),
  ];
  const set = server ? withComments(server, server.statements.filter((statement) => !sets(OWN_KEYS)(statement))) : [];
  const allowed = below.map((table) => [table.header, ...withComments(table, table.statements)]);
  const own = [
    `${block.slice(0, -CODEX_BLOCK_END.length)}${textOf(content, set)}`,
    ...allowed.map((lines) => textOf(content, lines)),
  ].join("\n");
  const old = server ? [server.header, ...server.statements.filter(sets(OWN_KEYS))] : [];
  const rest = withoutLastBlanks(without(content, [...marks, ...old, ...set, ...allowed.flat()]));
  return assertPersonsKept(content, `${rest ? `${rest}\n` : ""}${own}${CODEX_BLOCK_END}\n`);
}

/**
 * `content` without Dure's server, or `content` itself when it has none. Codex
 * refuses to start with a tool's table whose server is gone, so those go too,
 * also ones an earlier removal left. A setting someone else put in one of these
 * tables has no table any more and stays as a comment.
 */
export function withoutCodexBlock(content, isDureEntry) {
  const { server, below, marks, isDures, setAbove } = find(content, isDureEntry);
  const lines = (table, keys) => [
    table.header,
    ...table.statements.map((statement) =>
      sets(keys)(statement) ? statement : { ...statement, instead: asComment(textOf(content, [statement])) }),
  ];
  const isLeft = server === undefined && !setAbove.some(isServerPath);
  const old = [
    ...(isDures ? lines(server, OWN_KEYS) : []),
    ...(isDures || isLeft ? below.flatMap((table) => lines(table, ALLOWED_KEYS)) : []),
  ];
  if (old.length + marks.length === 0) return content;
  return assertPersonsKept(content, withoutLastBlanks(without(content, [...marks, ...old])));
}

/** `text` up to the end of its last line that holds something. */
const withoutLastBlanks = (text) => (text.trim() === "" ? "" : endLine(text).replace(/(\r?\n)(?:[ \t]*\r?\n)+$/, "$1"));
const endLine = (text) => (text === "" || text.endsWith("\n") ? text : `${text}\n`);
