import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";
import { afterEach, describe, expect, test } from "vitest";
import { readTransition, switchReport, turnWindows } from "./account-switch-records.mjs";
import { openStoreReadOnly, storeUrl } from "../../../cli/lib/backend-records.mjs";
import { readSwitchRecords } from "./account-switch-store.mjs";

const COMMAND = fileURLToPath(new URL("../account-switch-records.mjs", import.meta.url));

const HOUR = 3_600_000;
const UNTIL = Date.UTC(2026, 11, 20, 8, 0);
const START = UNTIL - 7 * 24 * HOUR;
const account = (id) => ({ kind: "credential_reference", reference_id: id, credential_generation: "g1" });
const DEFAULT = { kind: "provider_default" };

/** One `agent_runtime_transitions` row. */
function transitionRow({
  operation, agent = "agent-secret-1", state = "committed", provider = "claude", from = "native_cli", to = from,
  fromLogin = account("acct-secret-a"), toLogin = account("acct-secret-b"), requestedAt = START + HOUR,
  endedAt = requestedAt + 2_000, failure, supersededBy, predecessor, retainedReason, retainedLogin,
}) {
  const record = {
    schemaVersion: 1, state, journalRevision: 3, createdAtMs: requestedAt, updatedAtMs: endedAt,
    intent: {
      operationId: operation, requestedAtMs: requestedAt, targetInteractionProfile: to, targetExecutionProfile: toLogin,
      source: { agentId: agent, providerId: provider, interactionProfile: from, executionProfile: fromLogin },
    },
    ...(failure ? { targetFailure: failure } : {}),
    ...(supersededBy ? { supersededByOperationId: supersededBy } : {}),
    ...(predecessor ? { predecessorOperationId: predecessor } : {}),
    ...(retainedReason === undefined ? {} : { retainedReason }),
    ...(retainedLogin === undefined ? {} : { retainedLogin }),
  };
  return {
    operation_id: operation, agent_id: agent, state, record_json: JSON.stringify(record),
    created_at_ms: requestedAt, updated_at_ms: endedAt,
  };
}

const WRITER = { kind: "launch_failed", providerCode: "hmux_managed_conversation_writer_conflict" };

describe("the account-switch records report", () => {
  test("a transition is a switch only when its record names another login", () => {
    const moved = readTransition(transitionRow({ operation: "op-1" }));
    expect(moved).toMatchObject({ operation: "op-1", kind: "Claude, terminal", moved: true, state: "committed" });
    expect(readTransition(transitionRow({ operation: "op-2", toLogin: account("acct-secret-a") })).moved).toBe(false);
    expect(readTransition(transitionRow({
      operation: "op-3", toLogin: { ...account("acct-secret-a"), credential_generation: "g2" },
    })).moved).toBe(false);
    expect(readTransition(transitionRow({ operation: "op-4", fromLogin: DEFAULT, provider: "codex", from: "structured_protocol" })))
      .toMatchObject({ moved: true, kind: "Codex, Chat", toChat: true });
    expect(readTransition(transitionRow({ operation: "op-5", from: "structured_protocol", to: "native_cli" })).kind)
      .toBe("Claude, Chat → terminal");
    // Another provider's login is another account, also when both sides use the provider's own login.
    const provider = transitionRow({ operation: "op-8", fromLogin: DEFAULT, toLogin: DEFAULT });
    const toCodex = JSON.parse(provider.record_json);
    toCodex.intent.targetProviderId = "codex";
    expect(readTransition(provider).moved).toBe(false);
    expect(readTransition({ ...provider, record_json: JSON.stringify(toCodex) }).moved).toBe(true);
    expect(readTransition({ ...transitionRow({ operation: "op-6" }), record_json: "{" })).toEqual({ unreadable: true });
    expect(readTransition(transitionRow({ operation: "op-7", toLogin: { kind: "something_new" } }))).toEqual({ unreadable: true });
  });

  test("a switch that didn't commit carries the reason its record holds, as a closed code", () => {
    const reason = (row) => readTransition(transitionRow(row)).reason;
    expect(reason({ operation: "a", state: "repair_required", failure: WRITER }))
      .toBe("launch_failed (hmux_managed_conversation_writer_conflict)");
    expect(reason({ operation: "b", state: "superseded", failure: WRITER, supersededBy: "op-next" }))
      .toBe("launch_failed (hmux_managed_conversation_writer_conflict); superseded by op-next");
    expect(reason({ operation: "c", state: "source_retained" })).toBe("the record holds no reason");
    // Since store version 94 the record keeps why the source was kept (#2662).
    expect(reason({ operation: "c2", state: "source_retained", retainedReason: "agent_working" })).toBe("agent_working");
    expect(reason({ operation: "c3", state: "source_retained", retainedReason: "said: `rm` /x" })).toBe("unreadable");
    // Since store version 95 it names the login the reason is about, when not the source's own.
    const target = { state: "source_retained", retainedReason: "codex_app_server_credential_unavailable" };
    expect(reason({ operation: "c4", ...target, retainedLogin: "target" }))
      .toBe("codex_app_server_credential_unavailable (the target login's)");
    expect(reason({ operation: "c5", ...target, retainedLogin: "said: `rm` /x" }))
      .toBe("codex_app_server_credential_unavailable (the unreadable login's)");
    expect(reason({ operation: "d", state: "source_stopped" })).toBe("still source_stopped");
    expect(reason({ operation: "e", state: "repair_required", failure: { kind: "launch_failed", providerCode: "said: `rm` /x" } }))
      .toBe("launch_failed (unreadable)");
    expect(readTransition(transitionRow({ operation: "f", state: "source_stopped" })).endedAtMs).toBeUndefined();
  });

  test("a Chat's turn counts until a later switch to another login stops its runtime", () => {
    const fromB = (operation, hours, row) => transitionRow({
      operation, from: "structured_protocol", fromLogin: account("acct-secret-b"), requestedAt: START + hours * HOUR, ...row,
    });
    const transitions = [
      transitionRow({ operation: "chat-1", from: "structured_protocol", requestedAt: START + HOUR }),
      fromB("refused", 2, { toLogin: account("acct-secret-c"), state: "source_retained" }),
      fromB("waiting", 2.5, { toLogin: account("acct-secret-c"), state: "admitted" }),
      fromB("same-login", 3, { toLogin: account("acct-secret-b") }),
      fromB("back", 4, { toLogin: account("acct-secret-a"), endedAt: START + 5 * HOUR }),
      transitionRow({ operation: "terminal", agent: "agent-secret-2", requestedAt: START + 6 * HOUR }),
    ].map(readTransition);
    const windows = turnWindows(transitions);
    expect([...windows.keys()]).toEqual(["chat-1", "back"]);
    expect(windows.get("chat-1")).toEqual({ agent: "agent-secret-1", afterMs: START + HOUR + 2_000, beforeMs: START + 5 * HOUR });
    expect(windows.get("back").beforeMs).toBe(Number.MAX_SAFE_INTEGER);
  });

  test("the table counts switches by kind and final state, and lists what didn't commit", () => {
    const transitions = [
      transitionRow({ operation: "t-1", endedAt: START + HOUR + 1_000 }),
      transitionRow({ operation: "t-2", endedAt: START + HOUR + 3_000 }),
      transitionRow({ operation: "t-3", state: "repair_required", failure: WRITER, endedAt: START + 6 * HOUR }),
      transitionRow({ operation: "t-4", state: "admitted", endedAt: START + HOUR }),
      transitionRow({ operation: "t-5", state: "superseded", failure: WRITER, supersededBy: "t-6", endedAt: START + 30 * HOUR }),
      transitionRow({ operation: "t-6", predecessor: "t-5", requestedAt: START + 30 * HOUR, endedAt: START + 30 * HOUR + 4_000 }),
      transitionRow({ operation: "c-1", provider: "codex", from: "structured_protocol", fromLogin: DEFAULT }),
      transitionRow({ operation: "c-2", provider: "codex", from: "structured_protocol", state: "source_retained", endedAt: START + HOUR }),
      transitionRow({ operation: "ag-1", provider: "antigravity" }),
      transitionRow({ operation: "same", toLogin: account("acct-secret-a") }),
    ].map(readTransition);
    const text = switchReport({ transitions, finished: new Map([["c-1", true]]), days: 7, untilMs: UNTIL, unreadable: 2 });
    expect(text).toContain("**Account switches requested or settled, 2026-12-13 08:00 to 2026-12-20 08:00 UTC** (7 days, one backend's records)");
    expect(text).toContain("| Claude, terminal | 6 | 3 | 1 | 0 | 1 | 1 | 3s / 5h 00m |");
    expect(text).toContain("| Claude, Chat | 0 | 0 | 0 | 0 | 0 | 0 | – |");
    expect(text).toContain("| Codex, terminal | 0 | 0 | 0 | 0 | 0 | 0 | – |");
    expect(text).toContain("| Codex, Chat | 2 | 1 | 0 | 1 | 0 | 0 | 0s / 2s |");
    expect(text).toContain("| antigravity, terminal | 1 | 1 | 0 | 0 | 0 | 0 | 2s / 2s |");
    expect(text).toContain("- `t-3` Claude, terminal, requested 2026-12-13 09:00, result after 5h 00m: **repair_required**, launch_failed (hmux_managed_conversation_writer_conflict)");
    expect(text).toContain("- `t-5` Claude, terminal, requested 2026-12-13 09:00, result after 29h 00m: **superseded**, launch_failed (hmux_managed_conversation_writer_conflict); superseded by t-6");
    expect(text).toContain("- A switch retried after it failed has two records.");
    expect(text).toContain("- `t-4` Claude, terminal, requested 2026-12-13 09:00: **admitted**, still admitted");
    expect(text).toContain("- `c-2` Codex, Chat, requested 2026-12-13 09:00, result after 0s: **source_retained**, the record holds no reason");
    expect(text).not.toContain("`t-1`");
    expect(text).toContain("- Codex, Chat: 1 of 1 finished a turn on the new account before the agent's next switch.");
    expect(text).toContain("- Terminal agents: this store holds no turns of a terminal agent");
    expect(text).toContain("- No switch of Claude, Chat; Codex, terminal in these days: for them the stand-in run on each release is the only evidence.");
    expect(text).toContain("- 2 transition records could not be read and are left out.");
    expect(text).not.toMatch(/secret/u);
  });

  test("a Chat whose turns the store can't read is said so, and an empty week says none", () => {
    const transitions = [transitionRow({ operation: "x", from: "structured_protocol" })].map(readTransition);
    expect(switchReport({ transitions, finished: new Map(), days: 7, untilMs: UNTIL }))
      .toContain("- Claude, Chat: the store can't say for 1 of 1 switches whether the agent finished a turn on the new account.");
    const empty = switchReport({ transitions: [], finished: new Map(), days: 1, untilMs: UNTIL });
    expect(empty).toContain("**Not committed**\n\nNone.");
    expect(empty).toContain("- No switch of Claude, terminal; Claude, Chat; Codex, terminal; Codex, Chat in these days");
  });

  test("an operation ID as long as the backend allows prints whole", () => {
    const operation = `runtime-transition-${"a".repeat(141)}`;
    expect(operation).toHaveLength(160);
    expect(readTransition(transitionRow({ operation })).operation).toBe(operation);
  });
});

describe("reading a backend's store", () => {
  const folders = [];
  afterEach(() => {
    for (const folder of folders.splice(0)) fs.rmSync(folder, { recursive: true, force: true });
  });

  /** A store with the tables the command reads, in WAL mode as a backend keeps
   * it. With `keepOpen`, the writer stays open, as a running backend's does. */
  function store({ timeline = true, start = START, keepOpen = false } = {}) {
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), "account-switch-records-"));
    folders.push(folder);
    const file = path.join(folder, "application-state.sqlite3");
    const db = new DatabaseSync(file);
    db.exec("PRAGMA journal_mode = WAL");
    db.exec(`CREATE TABLE agent_runtime_transitions (operation_id TEXT PRIMARY KEY, idempotency_key TEXT, agent_id TEXT,
      state TEXT, journal_revision INTEGER, record_json TEXT, created_at_ms INTEGER, updated_at_ms INTEGER)`);
    if (timeline) {
      db.exec(`CREATE TABLE agent_interaction_sessions (interaction_session_id TEXT PRIMARY KEY, agent_id TEXT);
        CREATE TABLE agent_timeline_rows (interaction_session_id TEXT, sequence INTEGER, body_json TEXT, created_at_ms INTEGER)`);
    }
    const insert = db.prepare(`INSERT INTO agent_runtime_transitions VALUES (?, ?, ?, ?, 3, ?, ?, ?)`);
    for (const row of [
      transitionRow({ operation: "old", requestedAt: start - 2 * HOUR }),
      transitionRow({ operation: "settled-late", state: "repair_required", failure: WRITER,
        requestedAt: start - HOUR, endedAt: start + HOUR }),
      transitionRow({ operation: "chat-done", from: "structured_protocol", requestedAt: start + HOUR }),
      transitionRow({ operation: "chat-idle", agent: "agent-secret-2", from: "structured_protocol", requestedAt: start + 2 * HOUR }),
    ]) {
      insert.run(row.operation_id, `key-${row.operation_id}`, row.agent_id, row.state, row.record_json, row.created_at_ms, row.updated_at_ms);
    }
    if (timeline) {
      db.exec(`INSERT INTO agent_interaction_sessions VALUES ('session-1', 'agent-secret-1'), ('session-2', 'agent-secret-2')`);
      const row = db.prepare("INSERT INTO agent_timeline_rows VALUES (?, ?, ?, ?)");
      row.run("session-1", 1, JSON.stringify({ type: "lifecycle", state: "turn_completed" }), start + 2 * HOUR);
      row.run("session-2", 1, JSON.stringify({ type: "lifecycle", state: "turn_started" }), start + 3 * HOUR);
      row.run("session-2", 2, JSON.stringify({ type: "lifecycle", state: "turn_completed" }), start);
    }
    if (keepOpen) writers.push(db);
    else db.close();
    return file;
  }
  const writers = [];
  afterEach(() => {
    for (const db of writers.splice(0)) db.close();
  });

  test("opens the store by a mode=ro URI, not as immutable", () => {
    const file = path.join("relative", "application-state.sqlite3");
    expect(storeUrl(file).href).toBe(`${pathToFileURL(path.resolve(file)).href}?mode=ro`);
  });

  test("reads a live store read-only, with each Chat's turn on its new login", async () => {
    const file = store({ keepOpen: true });
    const db = await openStoreReadOnly(file);
    try {
      expect(() => db.exec("DELETE FROM agent_runtime_transitions")).toThrow(/readonly/u);
      const records = readSwitchRecords(db, START);
      expect(records.transitions.map((t) => t.operation)).toEqual(["settled-late", "chat-done", "chat-idle"]);
      expect(records.finished).toEqual(new Map([["chat-done", true], ["chat-idle", false]]));
      expect(records.unreadable).toBe(0);
      writers[0].exec(`UPDATE agent_runtime_transitions SET state = 'superseded' WHERE operation_id = 'settled-late'`);
      expect(readSwitchRecords(db, START).transitions[0].state).toBe("superseded");
    } finally {
      db.close();
    }
  });

  test("the command prints the table and nothing private, and refuses a wrong number of days", () => {
    // Only "old" is older than the day the command reads; "settled-late" settled in it.
    const file = store({ start: Date.now() - 23 * HOUR });
    const run = spawnSync(process.execPath, [COMMAND, file, "1"], { encoding: "utf8" });
    expect(run.stderr).toBe("");
    expect(run.status).toBe(0);
    expect(run.stdout).toContain("| Claude, terminal | 1 | 0 | 1 | 0 | 0 | 0 | 2h 00m / 2h 00m |");
    expect(run.stdout).toContain("| Claude, Chat | 2 | 2 | 0 | 0 | 0 | 0 | 2s / 2s |");
    expect(run.stdout).toContain("- Claude, Chat: 1 of 2 finished a turn on the new account before the agent's next switch.");
    expect(run.stdout).not.toMatch(/secret|sqlite/u);
    expect(run.stdout).not.toContain(path.dirname(file));
    const wrong = spawnSync(process.execPath, [COMMAND, file, "0"], { encoding: "utf8" });
    expect(wrong.status).toBe(2);
    expect(wrong.stderr).toContain("usage: node scripts/qa/account-switch-records.mjs");
  });

  test("a store without Chat turns leaves them unknown, and one without switch records is refused", async () => {
    const db = await openStoreReadOnly(store({ timeline: false }));
    try {
      expect(readSwitchRecords(db, START).finished.size).toBe(0);
    } finally {
      db.close();
    }
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), "account-switch-records-"));
    folders.push(folder);
    const file = path.join(folder, "empty.sqlite3");
    new DatabaseSync(file).close();
    const empty = await openStoreReadOnly(file);
    try {
      expect(() => readSwitchRecords(empty, START)).toThrow("this store holds no switch records");
    } finally {
      empty.close();
    }
  });
});
