// What a change does to a store, read from the store's list of its steps
// (#2774). Each store keeps one, `store-steps.sql` beside its crate: a
// `-- version N` section with the store the first step starts from, when that
// is not an empty file, then one `-- step A -> B` section per step, oldest
// first, each with the SQL the step runs on a store that every step before it
// made. The store's own test writes the list from the code and fails while the
// two differ, so the list says what the code does.
//
// A change's list is compared here with the one on the main it merges into: a
// step on main never changes, new steps follow main's newest one by one, and
// each new step is `additive` or `needs the lead`, with the reasons.
//
// Beside it, `store-rows.sql` holds sample rows in the same sections: the
// rows written right after each step, and what the step says it does to rows
// from before it (`-- sets table.column = value`, `-- drops table` or
// `-- drops table.column`). The store's tests build the store each older
// version held from both and open it. The rows of a step on main never
// change either: the stores main made hold them already.

export const STORES = Object.freeze([
  Object.freeze({
    name: "App store",
    crate: "dure-app-sqlite",
    steps: "crates/dure-app/sqlite/store-steps.sql",
    rows: "crates/dure-app/sqlite/store-rows.sql",
  }),
  Object.freeze({
    name: "Team store",
    crate: "dure-team-sqlite",
    steps: "crates/dure-app/team-sqlite/store-steps.sql",
    rows: "crates/dure-app/team-sqlite/store-rows.sql",
  }),
]);

export const ADDITIVE = "additive";
export const NEEDS_THE_LEAD = "needs the lead";

/** Writes every store's list from its code (scripts/write-store-steps.mjs). */
export const WRITE_COMMAND = "pnpm store:write";

/** The cargo arguments that run the stores' `store_steps` tests. */
export const storeStepsTestArgs = (manifest) => [
  "test",
  "--locked",
  "--manifest-path",
  manifest,
  ...STORES.flatMap((store) => ["-p", store.crate]),
  "--lib",
  "store_steps",
];

const HEADER = /^-- (?:version (\d+)|step (\d+) -> (\d+)(?: \(oldest reader (\d+), oldest writer (\d+)\))?)$/;

/**
 * The sections of a list: `{ start, steps }`, where `start` is the
 * `-- version N` section or null and each step is `{ from, to, reader,
 * writer, statements, line }` (reader and writer only where the store keeps
 * them). Statements are normalized (`splitStatements`).
 */
export function parseStoreSteps(text) {
  let start = null;
  const steps = [];
  for (const { match, line, lines } of sections(text)) {
    const statements = splitStatements(lines.join("\n"));
    if (match[1] !== undefined) {
      if (start || steps.length > 0) throw new Error(`line ${line}: only the first section may be a version`);
      start = { version: Number(match[1]), line, statements };
    } else {
      const step = { from: Number(match[2]), to: Number(match[3]), line, statements };
      if (match[4] !== undefined) Object.assign(step, { reader: Number(match[4]), writer: Number(match[5]) });
      steps.push(step);
    }
  }
  return { start, steps };
}

// A file's sections: each header's match and line, and the lines under it.
// Only comments and blank lines may come before the first.
function sections(text) {
  const found = [];
  for (const [index, line] of text.split("\n").entries()) {
    const match = HEADER.exec(line);
    if (match) found.push({ match, line: index + 1, lines: [] });
    else if (found.length > 0) found.at(-1).lines.push(line);
    else if (line.trim() !== "" && !line.startsWith("--")) {
      throw new Error(`line ${index + 1} comes before the first section: ${line}`);
    }
  }
  return found;
}

// What a section of sample rows says its step does to rows from before it.
const DECLARATION = /^-- (?:sets|drops) /;

/**
 * A store's sample rows by the version each section brings the store to:
 * `Map(version → { name, line, contents })`, where `contents` are what the
 * section says its step does to older rows, then its statements, each
 * normalized. Other comments are free to change.
 */
export function parseStoreRows(text) {
  const rows = new Map();
  for (const { match, line, lines } of sections(text)) {
    const version = Number(match[1] ?? match[3]);
    const name = match[1] === undefined ? `step ${match[2]} -> ${match[3]}` : `version ${version}`;
    if (match[4] !== undefined) throw new Error(`line ${line}: a section of sample rows names its step without its oldest reader and writer`);
    if (rows.has(version)) throw new Error(`line ${line}: version ${version} has rows above already`);
    // As the store's tests read them; a change to one is a change.
    const said = lines.filter((each) => DECLARATION.test(each)).map((each) => each.trimEnd());
    rows.set(version, { name, line, contents: [...said, ...splitStatements(lines.join("\n"))] });
  }
  return rows;
}

/**
 * A change's sample rows against main's: the problems that refuse it. The
 * rows of every version main's steps reach (`newest`) are main's, as its
 * steps are. Without main's rows (`base` null) nothing is compared.
 */
export function compareStoreRows({ base, head, newest }) {
  if (!base) return [];
  if (!head) return ["The sample rows are on main but not here: a store's tests build its older stores with them."];
  const problems = [];
  const versions = [...new Set([...base.keys(), ...head.keys()])].filter((version) => version <= newest);
  for (const version of versions.sort((left, right) => left - right)) {
    const kept = base.get(version);
    const rows = head.get(version);
    const where = (kept ?? rows).name;
    if (!kept || !rows || !sameStatements(kept.contents, rows.contents)) {
      problems.push(
        `The sample rows of ${where} here are not main's: those of a step on main never change, since the stores main made hold them. New rows, and what a new step does to older ones, go under the new step.`,
      );
    }
  }
  return problems;
}

export const stepName = (step) => `${step.from} -> ${step.to}`;

// SQL as tokens: comments and spacing are dropped, a bare word is lowercased,
// and a quoted name keeps its text in `name`. Only what telling statements
// apart and naming their tables needs.
const OPERATORS = ["->>", "->", "||", "<<", ">>", "<=", ">=", "==", "!=", "<>"];

function quoted(sql, open, close) {
  let index = open + 1;
  let value = "";
  for (;;) {
    const end = sql.indexOf(close, index);
    if (end === -1) throw new Error(`unterminated ${sql[open]} in SQL`);
    value += sql.slice(index, end);
    if (close !== "]" && sql[end + 1] === close) {
      value += close;
      index = end + 2;
    } else {
      return { value, next: end + 1 };
    }
  }
}

// Each pattern matches at one position only (sticky).
const SPACE = /\s+/y;
const WORD = /[A-Za-z_][A-Za-z0-9_$]*/y;
const NUMBER = /0x[0-9a-f]+|(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?/iy;
const matchAt = (pattern, sql, index) => {
  pattern.lastIndex = index;
  return pattern.exec(sql)?.[0];
};

function tokenize(sql) {
  const tokens = [];
  let index = 0;
  while (index < sql.length) {
    const space = matchAt(SPACE, sql, index);
    const word = matchAt(WORD, sql, index);
    const number = matchAt(NUMBER, sql, index);
    if (space) {
      index += space.length;
    } else if (sql.startsWith("--", index)) {
      const end = sql.indexOf("\n", index);
      index = end === -1 ? sql.length : end + 1;
    } else if (sql.startsWith("/*", index)) {
      const end = sql.indexOf("*/", index + 2);
      if (end === -1) throw new Error("unterminated /* in SQL");
      index = end + 2;
    } else if (["'", '"', "`", "["].includes(sql[index])) {
      const { value, next } = quoted(sql, index, sql[index] === "[" ? "]" : sql[index]);
      const text = sql.slice(index, next);
      tokens.push(sql[index] === "'" ? { text } : { text, name: value.toLowerCase() });
      index = next;
    } else if (word) {
      const lower = word.toLowerCase();
      tokens.push({ text: lower, word: lower, name: lower });
      index += word.length;
    } else if (number) {
      tokens.push({ text: number.toLowerCase() });
      index += number.length;
    } else {
      const operator = OPERATORS.find((candidate) => sql.startsWith(candidate, index)) ?? sql[index];
      tokens.push({ text: operator });
      index += operator.length;
    }
  }
  return tokens;
}

// A trigger's body holds statements of its own: it ends at the `END` that is
// not a CASE's.
function isTrigger(tokens) {
  const words = tokens.slice(0, 3).map((token) => token.word);
  return words[0] === "create" && (words[1] === "trigger" || words[2] === "trigger");
}

/** The statements of some SQL, each as its tokens joined by single spaces. */
export function splitStatements(sql) {
  return splitTokens(tokenize(sql)).map((tokens) => tokens.map((token) => token.text).join(" "));
}

function splitTokens(tokens) {
  const statements = [];
  let current = [];
  let body = false;
  let cases = 0;
  let ended = false;
  for (const token of tokens) {
    if (token.text === ";" && (!body || ended)) {
      if (current.length > 0) statements.push(current);
      current = [];
      body = false;
      cases = 0;
      ended = false;
      continue;
    }
    current.push(token);
    if (!isTrigger(current)) continue;
    if (token.word === "begin") body = true;
    else if (body && token.word === "case") cases += 1;
    else if (body && token.word === "end") {
      if (cases > 0) cases -= 1;
      else ended = true;
    }
  }
  if (current.length > 0) statements.push(current);
  return statements;
}

// What one statement does, as far as telling its kind needs.
function effect(statement) {
  const tokens = splitTokens(tokenize(statement))[0] ?? [];
  let at = 0;
  const word = () => tokens[at]?.word;
  const accept = (...words) => {
    if (!words.includes(word())) return false;
    at += 1;
    return true;
  };
  const skip = (...words) => {
    const start = at;
    for (const expected of words) {
      if (word() !== expected) {
        at = start;
        return false;
      }
      at += 1;
    }
    return true;
  };
  // A table or index name, maybe after its schema's.
  const name = () => {
    let value = tokens[at]?.name;
    at += 1;
    if (tokens[at]?.text === ".") {
      value = tokens[at + 1]?.name;
      at += 2;
    }
    return value;
  };
  const unknown = { type: "unknown", head: tokens.slice(0, 6).map((token) => token.text).join(" ") };

  if (accept("create")) {
    // A temporary or virtual table is no step to tell apart, but it is a
    // table: a later step that makes one of its name does not make a new one.
    const other = accept("temp", "temporary", "virtual");
    const unique = accept("unique");
    if (accept("table") && !unique) {
      skip("if", "not", "exists");
      const table = name();
      return other ? { ...unknown, makes: table } : { type: "createTable", table, fromRows: word() === "as" };
    }
    if (accept("index")) {
      skip("if", "not", "exists");
      const index = name();
      if (!accept("on")) return unknown;
      return { type: "createIndex", index, table: name(), unique };
    }
    return unknown;
  }
  if (accept("alter") && accept("table")) {
    const table = name();
    if (accept("add")) {
      accept("column");
      const column = name();
      return { type: "addColumn", table, column, ...addedColumn(tokens.slice(at)) };
    }
    if (accept("drop")) {
      accept("column");
      return { type: "dropColumn", table, column: name() };
    }
    if (accept("rename")) {
      if (accept("to")) return { type: "renameTable", table, to: name() };
      accept("column");
      const column = name();
      return accept("to") ? { type: "renameColumn", table, column, to: name() } : unknown;
    }
    return unknown;
  }
  if (accept("drop")) {
    const kind = word();
    if (!accept("table", "index")) return unknown;
    skip("if", "exists");
    return kind === "table" ? { type: "dropTable", table: name() } : { type: "dropIndex", index: name() };
  }
  if (accept("insert", "replace")) {
    if (tokens[0].word === "insert" && accept("or")) at += 1;
    return accept("into") ? { type: "write", table: name() } : unknown;
  }
  if (accept("update")) {
    if (accept("or")) at += 1;
    return { type: "rewrite", table: name() };
  }
  if (accept("delete") && accept("from")) return { type: "delete", table: name() };
  return unknown;
}

// SQLite adds a column to a table that has rows only when the column may be
// empty or has a constant default, and checks the table's rows against it:
// a CHECK they fail, or a REFERENCES with a default other than NULL, refuses
// to open the store. `unsure` is a column the step can't be sure to add.
function addedColumn(definition) {
  const words = definition.map((token) => token.word);
  // `ON DELETE SET DEFAULT` names no default.
  const at = words.findIndex((word, index) => word === "default" && words[index - 1] !== "set");
  const value = at === -1 ? null : definition.slice(at + 1).find((token) => token.text !== "+" && token.text !== "-");
  const empty = !value || value.word === "null";
  const constant = !value || (value.text !== "(" && !["current_time", "current_date", "current_timestamp"].includes(value.word));
  // `AS` makes a generated column; elsewhere it stands only inside a CHECK or
  // a default in parentheses, which are unsure anyway.
  const constrained = words.some((word) => ["primary", "unique", "generated", "as", "check"].includes(word));
  return {
    unsure: constrained || !constant || (words.includes("references") && !empty),
    required: words.some((word, index) => word === "not" && words[index + 1] === "null") && empty,
  };
}

/** The tables of a store at the start of its list. */
export function startingTables(list) {
  return tablesAfter(new Set(), list.start?.statements ?? []);
}

function tablesAfter(tables, statements) {
  const present = new Set(tables);
  for (const each of statements.map(effect)) {
    if (each.type === "createTable") present.add(each.table);
    if (each.makes) present.add(each.makes);
    if (each.type === "dropTable") present.delete(each.table);
    if (each.type === "renameTable") {
      present.delete(each.table);
      present.add(each.to);
    }
  }
  return present;
}

/**
 * What kind of change a step is: `{ kind, reasons, tables }`, where `tables`
 * are the store's tables after it. `tables` are those before it, and
 * `previous` the step before it, if any. A step is additive only when every
 * statement adds a table, an index that can't refuse rows already stored, or
 * a column that SQLite adds to a table whatever rows it holds.
 */
export function classifyStep(step, tables, previous = null) {
  const effects = step.statements.map(effect);
  const reasons = [];
  const present = new Set(tables);
  // Tables the step makes that the store did not have, such as a passing copy.
  const made = new Set();
  const remade = new Set();
  // A table made under a passing name and renamed to one the store had: the
  // new form of that table.
  const intoRemade = new Set();
  // Where a table the step renamed came from.
  const renamedFrom = new Map();
  const later = [];
  // A table the step may drop or rename: one it made, or the old or new form
  // of one it makes again. Any other holds rows of the store, even one this
  // list can't see made.
  const passing = (table) =>
    made.has(table) || remade.has(table) || intoRemade.has(table) || remade.has(renamedFrom.get(table));
  for (const each of effects) {
    switch (each.type) {
      case "createTable":
        if (present.has(each.table)) reasons.push(`creates table ${each.table}, which exists already`);
        else if (tables.has(each.table)) remade.add(each.table);
        else made.add(each.table);
        present.add(each.table);
        if (each.fromRows) later.push(() => writes(each.table));
        break;
      case "renameTable":
        present.delete(each.table);
        if (tables.has(each.to) && !present.has(each.to)) {
          remade.add(each.to);
          intoRemade.add(each.table);
        }
        present.add(each.to);
        renamedFrom.set(each.to, each.table);
        later.push(() => {
          if (!passing(each.table)) reasons.push(`renames table ${each.table} to ${each.to}`);
        });
        break;
      case "dropTable":
        present.delete(each.table);
        later.push(() => {
          if (!passing(each.table)) reasons.push(`drops table ${each.table}`);
        });
        break;
      case "createIndex":
        later.push(() => {
          if (each.unique && !made.has(each.table) && !remade.has(each.table)) {
            reasons.push(`adds unique index ${each.index} to table ${each.table}, whose rows may repeat already`);
          }
        });
        break;
      case "dropIndex":
        // Only the index of a table the step makes again comes back with it.
        later.push(() => {
          const back = effects.some(
            (other) => other.type === "createIndex" && other.index === each.index && remade.has(other.table),
          );
          if (!back) reasons.push(`drops index ${each.index}`);
        });
        break;
      case "addColumn":
        if (each.unsure) reasons.push(`can't tell what adding column ${each.table}.${each.column} does`);
        else if (each.required) reasons.push(`adds column ${each.table}.${each.column}, which may not be empty and has no default`);
        break;
      case "dropColumn":
        reasons.push(`drops column ${each.table}.${each.column}`);
        break;
      case "renameColumn":
        reasons.push(`renames column ${each.table}.${each.column} to ${each.to}`);
        break;
      case "write":
        later.push(() => writes(each.table));
        break;
      case "rewrite":
        reasons.push(`rewrites rows of ${each.table}`);
        break;
      case "delete":
        reasons.push(`deletes rows of ${each.table}`);
        break;
      default:
        if (each.makes) present.add(each.makes);
        reasons.push(`can't tell what \`${each.head}\` does`);
    }
  }
  // Rows copied into the new form of a table belong to making it again.
  function writes(table) {
    if (!remade.has(table) && !intoRemade.has(table)) reasons.push(`writes rows into ${table}`);
  }
  for (const each of later) each();
  reasons.unshift(...[...remade].map((table) => `makes table ${table} again`));
  if (step.statements.length === 0) reasons.push("runs no SQL: only the version moves");
  for (const [field, who] of [["reader", "read"], ["writer", "write"]]) {
    if (previous?.[field] !== undefined && step[field] > previous[field]) {
      reasons.push(`raises the oldest version that may ${who} the store from ${previous[field]} to ${step[field]}`);
    }
  }
  const distinct = [...new Set(reasons)];
  return { kind: distinct.length === 0 ? ADDITIVE : NEEDS_THE_LEAD, reasons: distinct, tables: tablesAfter(tables, step.statements) };
}

const startVersion = (list) => list.start?.version ?? 0;
/** The version a list's newest step brings its store to. */
export const newestVersion = (list) => list.steps.at(-1)?.to ?? startVersion(list);
// The step that would follow a list's newest.
function nextAfter(list) {
  const from = newestVersion(list);
  return { from, to: from + 1 };
}

const sameStatements = (left, right) =>
  left.length === right.length && left.every((statement, index) => statement === right[index]);
const sameStep = (left, right) =>
  left.from === right.from &&
  left.to === right.to &&
  left.reader === right.reader &&
  left.writer === right.writer &&
  sameStatements(left.statements, right.statements);

/**
 * A change's list against main's: `{ problems, newest, added, next }`.
 * `problems` refuse the change; `newest` is main's newest step; `added` are
 * the change's new steps with their kind; `next` is the number a new step
 * takes after them. Without main's list (`base` null) only the change's own
 * numbering is checked, and every step counts as main's.
 */
export function compareStoreSteps({ base, head }) {
  const problems = [];
  if (base) {
    const changed = base.start
      ? !head.start || head.start.version !== base.start.version || !sameStatements(head.start.statements, base.start.statements)
      : head.start !== null;
    if (changed) {
      problems.push(
        `The store the first step starts from (\`-- version ${base.start?.version ?? "…"}\`) changed. Main's stores were made from it: put the change in a new step at the end.`,
      );
    }
    for (const [index, kept] of base.steps.entries()) {
      const step = head.steps[index];
      if (!step) {
        problems.push(`Step ${stepName(kept)} is on main but not here: a step on main is never removed. If this branch is behind main, merge main into it.`);
      } else if (step.from !== kept.from || step.to !== kept.to) {
        problems.push(`Main's step ${stepName(kept)} is step ${stepName(step)} here: steps on main keep their numbers and their order.`);
      } else if (!sameStep(step, kept)) {
        problems.push(
          `Step ${stepName(kept)} here is not main's: a step on main never changes. A change to it goes in a new step at the end; a new step takes ${stepName(nextAfter(base))}, the next free one (merge main into this branch first if it is behind).`,
        );
      }
    }
  }
  const shipped = base ? base.steps.length : head.steps.length;
  const newest = (base ?? head).steps.at(-1) ?? null;
  let { from: expected } = nextAfter(base ?? head);
  if (!base) {
    expected = startVersion(head);
    for (const step of head.steps) {
      if (step.from !== expected || step.to !== expected + 1) {
        problems.push(`Step ${stepName(step)} should be ${expected} -> ${expected + 1}: each step follows the one before it by one.`);
      }
      expected += 1;
    }
  }
  let tables = startingTables(head);
  for (const step of head.steps.slice(0, shipped)) tables = tablesAfter(tables, step.statements);
  const added = [];
  let previous = head.steps[shipped - 1] ?? null;
  for (const step of head.steps.slice(shipped)) {
    if (step.from !== expected || step.to !== expected + 1) {
      const taken = step.from >= expected
        ? ""
        : step.from < startVersion(base) || base.steps.some((kept) => kept.from === step.from)
          ? ` Step ${stepName(step)} is taken on main.`
          : ` A step before it here takes ${stepName(step)}.`;
      problems.push(`This change's step ${stepName(step)} must be ${expected} -> ${expected + 1}, the next free one.${taken}`);
    }
    const kind = classifyStep(step, tables, previous);
    added.push({ step, kind: kind.kind, reasons: kind.reasons });
    tables = kind.tables;
    previous = step;
    expected += 1;
  }
  return { problems, newest, added, next: { from: expected, to: expected + 1 } };
}

/** The report of one store's comparison as lines of text. */
export function storeReport(store, { problems, newest, added, next }, compared) {
  const lines = [`${store.name} (${store.steps})`];
  lines.push(newest ? `  ${compared ? "main's" : "the"} newest step: ${stepName(newest)}` : "  no steps yet");
  for (const { step, kind, reasons } of added) {
    lines.push(`  step ${stepName(step)}: ${kind}`);
    for (const reason of reasons) lines.push(`    - ${reason}`);
  }
  if (added.length === 0) lines.push(`  no new step; the next one is ${stepName(next)}`);
  for (const problem of problems) lines.push(`  refused: ${problem}`);
  return lines;
}

/** The same report as Markdown, for a CI job's summary. */
export function storeSummary(store, { problems, newest, added, next }, compared) {
  const lines = [`### ${store.name}`, ""];
  lines.push(newest ? `${compared ? "Main's" : "The"} newest step: ${stepName(newest)}.` : "No steps yet.", "");
  if (added.length === 0) lines.push(`No new step; the next one is ${stepName(next)}.`, "");
  else {
    lines.push("| Step | Kind | Why |", "| --- | --- | --- |");
    for (const { step, kind, reasons } of added) {
      lines.push(`| ${stepName(step)} | ${kind} | ${reasons.join("; ").replaceAll("|", "\\|") || "—"} |`);
    }
    lines.push("");
  }
  for (const problem of problems) lines.push(`- **Refused:** ${problem}`);
  if (problems.length > 0) lines.push("");
  return lines;
}
