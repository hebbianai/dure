import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  ADDITIVE,
  classifyStep,
  compareStoreRows,
  compareStoreSteps,
  NEEDS_THE_LEAD,
  newestVersion,
  parseStoreRows,
  parseStoreSteps,
  splitStatements,
  STORES,
  storeStepsTestArgs,
} from "./store-steps.mjs";

const repositoryRoot = path.resolve(import.meta.dirname, "../..");

// A list from its sections: [header, sql] pairs after the file's comment.
const list = (...sections) =>
  ["-- The steps of a store.", ...sections.flatMap(([header, sql]) => ["", header, sql])].join("\n");
const START = ["-- version 1", "CREATE TABLE agents (id TEXT PRIMARY KEY, name TEXT);"];
const MAIN = [
  START,
  ["-- step 1 -> 2 (oldest reader 1, oldest writer 1)", "CREATE TABLE notes (id TEXT PRIMARY KEY);"],
  ["-- step 2 -> 3 (oldest reader 1, oldest writer 1)", "CREATE INDEX notes_by_id ON notes (id);"],
];
const step3 = (sql, oldest = "(oldest reader 1, oldest writer 1)") => [`-- step 3 -> 4 ${oldest}`, sql];

const compare = (base, head) =>
  compareStoreSteps({ base: base === null ? null : parseStoreSteps(list(...base)), head: parseStoreSteps(list(...head)) });

// What a new step after MAIN is.
const kindOf = (sql, oldest) => compare(MAIN, [...MAIN, step3(sql, oldest)]).added[0];

describe("store steps", () => {
  it("reads a list's sections, with statements whatever their spacing and comments", () => {
    const parsed = parseStoreSteps(
      list(START, ["-- step 1 -> 2 (oldest reader 1, oldest writer 53)", "-- why\nCREATE  TABLE notes (\n  id TEXT /* key */\n);\n\nDROP INDEX x;"], ["-- step 2 -> 3", ""]),
    );
    expect(parsed.start).toEqual({ version: 1, line: 3, statements: ["create table agents ( id text primary key , name text )"] });
    expect(parsed.steps).toEqual([
      { from: 1, to: 2, reader: 1, writer: 53, line: 6, statements: ["create table notes ( id text )", "drop index x"] },
      { from: 2, to: 3, line: 14, statements: [] },
    ]);
    expect(() => parseStoreSteps("CREATE TABLE x (y);\n-- step 0 -> 1\n")).toThrow("line 1 comes before the first section");
    expect(() => parseStoreSteps("-- step 0 -> 1\n\n-- version 1\n")).toThrow("only the first section may be a version");
  });

  it("splits statements only where they end, keeping quoted text and a trigger's body whole", () => {
    expect(splitStatements("INSERT INTO a VALUES ('x; y', \"b;\"); -- ; here\nUPDATE a SET [c;] = 1")).toEqual([
      "insert into a values ( 'x; y' , \"b;\" )",
      "update a set [c;] = 1",
    ]);
    expect(
      splitStatements("CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE a SET n = CASE WHEN 1 THEN 2 END; DELETE FROM b; END; DROP TABLE c;"),
    ).toEqual([
      "create trigger t after insert on a begin update a set n = case when 1 then 2 end ; delete from b ; end",
      "drop table c",
    ]);
    expect(splitStatements("SELECT 'it''s'; SELECT x->>'$.a'")).toEqual(["select 'it''s'", "select x ->> '$.a'"]);
  });

  it("calls a new table, an index and a column that may be empty or has a constant default additive", () => {
    for (const sql of [
      "CREATE TABLE IF NOT EXISTS marks (agent TEXT NOT NULL REFERENCES agents (id), at INTEGER NOT NULL);\nCREATE UNIQUE INDEX marks_by_agent ON marks (agent);",
      "CREATE INDEX IF NOT EXISTS agents_by_name ON main.agents (name);",
      "ALTER TABLE agents ADD COLUMN muted INTEGER;",
      "ALTER TABLE agents ADD COLUMN kind TEXT NOT NULL DEFAULT 'chat' COLLATE NOCASE;",
      "ALTER TABLE agents ADD rank INTEGER NOT NULL DEFAULT -1;",
      "ALTER TABLE agents ADD COLUMN parent TEXT REFERENCES agents (id) ON DELETE SET NULL;",
    ]) {
      expect(kindOf(sql), sql).toMatchObject({ kind: ADDITIVE, reasons: [] });
    }
  });

  it.each([
    ["ALTER TABLE agents RENAME TO agents_old;\nCREATE TABLE agents (id TEXT PRIMARY KEY);\nINSERT INTO agents SELECT id FROM agents_old;\nDROP TABLE agents_old;", ["makes table agents again"]],
    ["CREATE TABLE agents_again (id TEXT PRIMARY KEY);\nINSERT INTO agents_again SELECT id FROM agents;\nDROP INDEX agents_by_name;\nDROP TABLE agents;\nALTER TABLE agents_again RENAME TO agents;\nCREATE INDEX agents_by_name ON agents (id);", ["makes table agents again"]],
    ["CREATE TABLE IF NOT EXISTS notes (id TEXT PRIMARY KEY, body TEXT);", ["creates table notes, which exists already"]],
    ["ALTER TABLE notes RENAME TO memos;", ["renames table notes to memos"]],
    ["DROP TABLE IF EXISTS notes;", ["drops table notes"]],
    ["DROP INDEX notes_by_id;", ["drops index notes_by_id"]],
    // An index made again on a table that keeps its rows may lose what it held to.
    ["DROP INDEX notes_by_id;\nCREATE INDEX notes_by_id ON notes (body);", ["drops index notes_by_id"]],
    ["CREATE INDEX IF NOT EXISTS notes_by_id ON notes (body);\nDROP INDEX notes_by_id;", ["drops index notes_by_id"]],
    // A table this list can't see made still holds rows.
    ["DROP TABLE agent_search;", ["drops table agent_search"]],
    ["ALTER TABLE agent_search RENAME TO search;", ["renames table agent_search to search"]],
    ["CREATE UNIQUE INDEX search_by_id ON agent_search (id);", ["adds unique index search_by_id to table agent_search, whose rows may repeat already"]],
    ["CREATE UNIQUE INDEX agents_by_name ON agents (name);", ["adds unique index agents_by_name to table agents, whose rows may repeat already"]],
    ["ALTER TABLE agents ADD COLUMN kind TEXT NOT NULL;", ["adds column agents.kind, which may not be empty and has no default"]],
    ["ALTER TABLE agents ADD COLUMN kind TEXT NOT NULL DEFAULT NULL;", ["adds column agents.kind, which may not be empty and has no default"]],
    ["ALTER TABLE agents ADD COLUMN owner TEXT NOT NULL REFERENCES agents (id) ON DELETE SET DEFAULT;", ["adds column agents.owner, which may not be empty and has no default"]],
    // SQLite refuses these on a table that has rows the column doesn't fit.
    ["ALTER TABLE agents ADD COLUMN kind TEXT NOT NULL DEFAULT 'chat' CHECK (kind IN ('run'));", ["can't tell what adding column agents.kind does"]],
    ["ALTER TABLE agents ADD COLUMN owner TEXT DEFAULT 'me' REFERENCES agents (id);", ["can't tell what adding column agents.owner does"]],
    ["ALTER TABLE agents ADD COLUMN seen_at TEXT DEFAULT CURRENT_TIMESTAMP;", ["can't tell what adding column agents.seen_at does"]],
    ["ALTER TABLE agents ADD COLUMN seen_at INTEGER DEFAULT (unixepoch());", ["can't tell what adding column agents.seen_at does"]],
    ["ALTER TABLE agents ADD COLUMN upper_name TEXT GENERATED ALWAYS AS (upper(name)) VIRTUAL;", ["can't tell what adding column agents.upper_name does"]],
    ["ALTER TABLE agents DROP COLUMN name;", ["drops column agents.name"]],
    ["ALTER TABLE agents RENAME name TO label;", ["renames column agents.name to label"]],
    ["CREATE TABLE names (id TEXT);\nINSERT OR IGNORE INTO names SELECT name FROM agents;", ["writes rows into names"]],
    ["CREATE TABLE names AS SELECT name FROM agents;", ["writes rows into names"]],
    ["UPDATE OR REPLACE agents SET name = lower(name);", ["rewrites rows of agents"]],
    ["DELETE FROM notes WHERE id IS NULL;", ["deletes rows of notes"]],
    ["CREATE TRIGGER notes_cap AFTER INSERT ON notes BEGIN DELETE FROM notes WHERE 0; END;", ["can't tell what `create trigger notes_cap after insert on` does"]],
    ["PRAGMA user_version = 4;", ["can't tell what `pragma user_version = 4` does"]],
    ["", ["runs no SQL: only the version moves"]],
  ])("needs the lead for %s", (sql, reasons) => {
    expect(kindOf(sql)).toMatchObject({ kind: NEEDS_THE_LEAD, reasons });
  });

  it("needs the lead for a step that raises the oldest version that may read or write the store", () => {
    expect(kindOf("CREATE TABLE marks (id TEXT);", "(oldest reader 4, oldest writer 1)")).toMatchObject({
      kind: NEEDS_THE_LEAD,
      reasons: ["raises the oldest version that may read the store from 1 to 4"],
    });
    expect(kindOf("CREATE TABLE marks (id TEXT);", "(oldest reader 1, oldest writer 4)").reasons).toEqual([
      "raises the oldest version that may write the store from 1 to 4",
    ]);
  });

  it("knows the tables every earlier step left, so a table made again later is told apart from a new one", () => {
    const tables = new Set(["agents"]);
    const made = classifyStep(parseStoreSteps(list(["-- step 1 -> 2", "CREATE TABLE notes (id TEXT);"])).steps[0], tables);
    expect([...made.tables].sort()).toEqual(["agents", "notes"]);
    const remade = classifyStep(
      parseStoreSteps(list(["-- step 2 -> 3", "ALTER TABLE notes RENAME TO notes_old; CREATE TABLE notes (id TEXT); DROP TABLE notes_old;"])).steps[0],
      made.tables,
    );
    expect(remade).toMatchObject({ kind: NEEDS_THE_LEAD, reasons: ["makes table notes again"] });
    expect([...remade.tables].sort()).toEqual(["agents", "notes"]);

    // A virtual table holds rows too: making one of its name later makes no
    // new table, so dropping that one drops the rows.
    const virtual = classifyStep(
      parseStoreSteps(list(["-- step 3 -> 4", "CREATE VIRTUAL TABLE agent_search USING fts5(name);"])).steps[0],
      remade.tables,
    );
    expect(virtual.reasons).toEqual(["can't tell what `create virtual table agent_search using fts5` does"]);
    const hidden = classifyStep(
      parseStoreSteps(list(["-- step 4 -> 5", "CREATE TABLE IF NOT EXISTS agent_search (name TEXT);\nDROP TABLE agent_search;"])).steps[0],
      virtual.tables,
    );
    expect(hidden).toMatchObject({
      kind: NEEDS_THE_LEAD,
      reasons: ["creates table agent_search, which exists already", "drops table agent_search"],
    });
  });

  it("passes new steps that follow main's newest, and names the next free one when there are none", () => {
    expect(compare(MAIN, MAIN)).toMatchObject({ problems: [], added: [], next: { from: 3, to: 4 } });
    const result = compare(MAIN, [...MAIN, step3("CREATE TABLE marks (id TEXT);"), ["-- step 4 -> 5 (oldest reader 1, oldest writer 1)", "DELETE FROM marks;"]]);
    expect(result.problems).toEqual([]);
    expect(result.newest).toMatchObject({ from: 2, to: 3 });
    expect(result.added.map(({ step, kind }) => [step.from, step.to, kind])).toEqual([
      [3, 4, ADDITIVE],
      [4, 5, NEEDS_THE_LEAD],
    ]);
    expect(result.next).toEqual({ from: 5, to: 6 });
    // Spacing and comments are not a change to a step.
    const respaced = [START, [MAIN[1][0], "-- notes\nCREATE TABLE notes (\n    id TEXT PRIMARY KEY\n);"], MAIN[2]];
    expect(compare(MAIN, respaced).problems).toEqual([]);
  });

  // Proof that the numbering check can fail: one wrong change for each rule.
  it.each([
    [
      "a step on main that changed",
      [START, [MAIN[1][0], "CREATE TABLE notes (id TEXT PRIMARY KEY, body TEXT);"], MAIN[2]],
      "Step 1 -> 2 here is not main's: a step on main never changes. A change to it goes in a new step at the end; a new step takes 3 -> 4, the next free one (merge main into this branch first if it is behind).",
    ],
    [
      "a step on main whose oldest reader changed",
      [START, ["-- step 1 -> 2 (oldest reader 2, oldest writer 1)", MAIN[1][1]], MAIN[2]],
      "Step 1 -> 2 here is not main's: a step on main never changes. A change to it goes in a new step at the end; a new step takes 3 -> 4, the next free one (merge main into this branch first if it is behind).",
    ],
    ["steps on main in another order", [START, ["-- step 1 -> 2 (oldest reader 1, oldest writer 1)", MAIN[2][1]], ["-- step 2 -> 3 (oldest reader 1, oldest writer 1)", MAIN[1][1]]], "Step 1 -> 2 here is not main's"],
    ["a step on main that is gone", [START, MAIN[1]], "Step 2 -> 3 is on main but not here: a step on main is never removed. If this branch is behind main, merge main into it."],
    ["a renumbered step on main", [START, MAIN[1], ["-- step 3 -> 4 (oldest reader 1, oldest writer 1)", MAIN[2][1]]], "Main's step 2 -> 3 is step 3 -> 4 here: steps on main keep their numbers and their order."],
    ["the starting store that changed", [[START[0], "CREATE TABLE agents (id TEXT PRIMARY KEY, name TEXT, kind TEXT);"], MAIN[1], MAIN[2]], "The store the first step starts from (`-- version 1`) changed."],
    // A change that took a number main has since taken, after it merged main.
    ["a new step whose number main took", [...MAIN, ["-- step 2 -> 3 (oldest reader 1, oldest writer 1)", "CREATE TABLE marks (id TEXT);"]], "This change's step 2 -> 3 must be 3 -> 4, the next free one. Step 2 -> 3 is taken on main."],
    ["two new steps with one number", [...MAIN, step3("CREATE TABLE marks (id TEXT);"), step3("CREATE TABLE tags (id TEXT);")], "This change's step 3 -> 4 must be 4 -> 5, the next free one. A step before it here takes 3 -> 4."],
    ["a new step that skips a number", [...MAIN, ["-- step 4 -> 5 (oldest reader 1, oldest writer 1)", "CREATE TABLE marks (id TEXT);"]], "This change's step 4 -> 5 must be 3 -> 4, the next free one."],
    ["a new step that moves two versions", [...MAIN, ["-- step 3 -> 5 (oldest reader 1, oldest writer 1)", "CREATE TABLE marks (id TEXT);"]], "This change's step 3 -> 5 must be 3 -> 4, the next free one."],
  ])("refuses %s", (_, head, problem) => {
    const { problems } = compare(MAIN, head);
    expect(problems.length).toBeGreaterThan(0);
    expect(problems[0]).toContain(problem);
  });

  it("says main took a number below the version its stores start at", () => {
    expect(compare([START], [START, ["-- step 0 -> 1", "CREATE TABLE marks (id TEXT);"]]).problems).toEqual([
      "This change's step 0 -> 1 must be 1 -> 2, the next free one. Step 0 -> 1 is taken on main.",
    ]);
  });

  it("checks a list's own numbering when main has none", () => {
    expect(compare(null, MAIN)).toMatchObject({ problems: [], added: [], newest: { from: 2, to: 3 }, next: { from: 3, to: 4 } });
    expect(compare(null, [START, MAIN[1], ["-- step 1 -> 2", "CREATE TABLE marks (id TEXT);"]]).problems).toEqual([
      "Step 1 -> 2 should be 2 -> 3: each step follows the one before it by one.",
    ]);
    expect(compare(null, [["-- step 1 -> 2", "CREATE TABLE marks (id TEXT);"]]).problems).toEqual([
      "Step 1 -> 2 should be 0 -> 1: each step follows the one before it by one.",
    ]);
  });

  it("writes the lists with the store_steps test of each store", () => {
    expect(storeStepsTestArgs("Cargo.toml")).toEqual([
      "test",
      "--locked",
      "--manifest-path",
      "Cargo.toml",
      "-p",
      "dure-app-sqlite",
      "-p",
      "dure-team-sqlite",
      "--lib",
      "store_steps",
    ]);
    for (const test of ["crates/dure-app/sqlite/src/schema/migration/steps.rs", "crates/dure-app/team-sqlite/src/tests/steps.rs"]) {
      expect(readFileSync(path.join(repositoryRoot, test), "utf8")).toContain("fn store_steps_lists_what_every_step_runs()");
    }
  });

  it("reads sample rows by version, with what a step says it does to older rows and not other comments", () => {
    const rows = parseStoreRows(
      list(
        ["-- version 1", "-- an agent\nINSERT INTO agents (id)\nVALUES ('agents.id');"],
        ["-- step 2 -> 3", "-- sets  agents.name = 'x'\n-- drops notes\n-- why: names are kept"],
      ),
    );
    expect([...rows]).toEqual([
      [1, { name: "version 1", line: 3, contents: ["insert into agents ( id ) values ( 'agents.id' )"] }],
      [3, { name: "step 2 -> 3", line: 8, contents: ["-- sets  agents.name = 'x'", "-- drops notes"] }],
    ]);
    expect(() => parseStoreRows(list(["-- step 0 -> 1", ""], ["-- step 0 -> 1", ""]))).toThrow(
      "line 6: version 1 has rows above already",
    );
    expect(() => parseStoreRows(list(["-- step 0 -> 1 (oldest reader 1, oldest writer 1)", ""]))).toThrow(
      "line 3: a section of sample rows names its step without its oldest reader and writer",
    );
  });

  it("keeps the sample rows of every step on main as main's, and takes new ones under a new step", () => {
    const main = parseStoreRows(list(["-- version 1", "INSERT INTO agents (id) VALUES ('a');"], ["-- step 1 -> 2", "-- drops agents.name"]));
    const rows = (...sections) => parseStoreRows(list(...sections));
    const newest = newestVersion(parseStoreSteps(list(...MAIN)));
    expect(newest).toBe(3);
    const compared = (head) => compareStoreRows({ base: main, head, newest });
    const kept = [
      ["-- version 1", "-- the first agent\nINSERT INTO agents (id)\n  VALUES ('a');"],
      ["-- step 1 -> 2", "-- drops agents.name"],
    ];
    expect(compared(rows(...kept, ["-- step 3 -> 4", "INSERT INTO marks (id) VALUES ('m');\n-- sets agents.id = 'b'"]))).toEqual([]);
    const refused = (where) =>
      `The sample rows of ${where} here are not main's: those of a step on main never change, since the stores main made hold them. New rows, and what a new step does to older ones, go under the new step.`;
    expect(compared(rows(["-- version 1", "INSERT INTO agents (id) VALUES ('b');"], kept[1]))).toEqual([refused("version 1")]);
    expect(compared(rows(kept[0], ["-- step 1 -> 2", "-- drops agents"]))).toEqual([refused("step 1 -> 2")]);
    expect(compared(rows(kept[0], ["-- step 1 -> 2", "-- drops  agents.name"]))).toEqual([refused("step 1 -> 2")]);
    expect(compared(rows(kept[0]))).toEqual([refused("step 1 -> 2")]);
    expect(compared(rows(...kept, ["-- step 2 -> 3", "INSERT INTO notes (id) VALUES ('n');"]))).toEqual([refused("step 2 -> 3")]);
    expect(compared(null)).toEqual(["The sample rows are on main but not here: a store's tests build its older stores with them."]);
    expect(compareStoreRows({ base: null, head: rows(["-- step 0 -> 1", "INSERT INTO x VALUES (1);"]), newest })).toEqual([]);
  });

  it.each(STORES)("reads the $name's sample rows, which follow its steps", (store) => {
    const steps = parseStoreSteps(readFileSync(path.join(repositoryRoot, store.steps), "utf8"));
    const rows = parseStoreRows(readFileSync(path.join(repositoryRoot, store.rows), "utf8"));
    const versions = new Set([steps.start?.version, ...steps.steps.map((step) => step.to)]);
    expect([...rows.keys()].filter((version) => !versions.has(version))).toEqual([]);
  });

  it.each(STORES)("reads the $name's list, which numbers its steps one by one from its start", (store) => {
    const parsed = parseStoreSteps(readFileSync(path.join(repositoryRoot, store.steps), "utf8"));
    expect(parsed.steps.length).toBeGreaterThan(0);
    expect(compareStoreSteps({ base: null, head: parsed }).problems).toEqual([]);
    expect(compareStoreSteps({ base: parsed, head: parsed })).toMatchObject({ problems: [], added: [] });
  });
});
