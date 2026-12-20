import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, test } from "vitest";
import { duration, readTransition, switchReport, turnWindows } from "./account-switch-records.mjs";
import { openStoreReadOnly, readSwitchRecords } from "./account-switch-store.mjs";

const HOUR = 3_600_000;
const UNTIL = Date.UTC(2026, 11, 20, 8, 0);
const START = UNTIL - 7 * 24 * HOUR;
const account = (id) => ({ kind: "credential_reference", reference_id: id, credential_generation: "g1" });
const DEFAULT = { kind: "provider_default" };

/** One `agent_runtime_transitions` row. */
function transitionRow({
  operation, agent = "agent-secret-1", state = "committed", provider = "claude", from = "native_cli", to = from,
  fromLogin = account("acct-secret-a"), toLogin = account("acct-secret-b"), requestedAt = START + HOUR,
  endedAt = requestedAt + 2_000, failure, supersededBy,
}) {
  const record = {
    schemaVersion: 1, state, journalRevision: 3, createdAtMs: requestedAt, updatedAtMs: endedAt,
    intent: {
      operationId: operation, requestedAtMs: requestedAt, targetInteractionProfile: to, targetExecutionProfile: toLogin,
      source: { agentId: agent, providerId: provider, interactionProfile: from, executionProfile: fromLogin },
    },
    ...(failure ? { targetFailure: failure } : {}),
    ...(supersededBy ? { supersededByOperationId: supersededBy } : {}),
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
    expect(reason({ operation: "d", state: "source_stopped" })).toBe("still source_stopped");
    expect(reason({ operation: "e", state: "repair_required", failure: { kind: "launch_failed", providerCode: "said: `rm` /x" } }))
      .toBe("launch_failed (unreadable)");
    expect(readTransition(transitionRow({ operation: "f", state: "source_stopped" })).endedAtMs).toBeUndefined();
  });

  test("a Chat's turn counts until the agent's next switch to another login, not its next change", () => {
    const transitions = [
      transitionRow({ operation: "chat-1", from: "structured_protocol", requestedAt: START + HOUR }),
      transitionRow({ operation: "same-login", from: "structured_protocol", fromLogin: account("acct-secret-b"),
        toLogin: account("acct-secret-b"), requestedAt: START + 2 * HOUR }),
      transitionRow({ operation: "back", from: "structured_protocol", fromLogin: account("acct-secret-b"),
        toLogin: account("acct-secret-a"), requestedAt: START + 3 * HOUR }),
      transitionRow({ operation: "terminal", agent: "agent-secret-2", requestedAt: START + 4 * HOUR }),
    ].map(readTransition);
    const windows = turnWindows(transitions);
    expect([...windows.keys()]).toEqual(["chat-1", "back"]);
    expect(windows.get("chat-1")).toEqual({ agent: "agent-secret-1", afterMs: START + HOUR + 2_000, beforeMs: START + 3 * HOUR });
    expect(windows.get("back").beforeMs).toBe(Number.MAX_SAFE_INTEGER);
  });

  test("the table counts switches by kind and final state, and lists what didn't commit", () => {
    const transitions = [
      transitionRow({ operation: "t-1", endedAt: START + HOUR + 1_000 }),
      transitionRow({ operation: "t-2", endedAt: START + HOUR + 3_000 }),
      transitionRow({ operation: "t-3", state: "repair_required", failure: WRITER, endedAt: START + 6 * HOUR }),
      transitionRow({ operation: "t-4", state: "admitted", endedAt: START + HOUR }),
      transitionRow({ operation: "c-1", provider: "codex", from: "structured_protocol", fromLogin: DEFAULT }),
      transitionRow({ operation: "c-2", provider: "codex", from: "structured_protocol", state: "source_retained", endedAt: START + HOUR }),
      transitionRow({ operation: "ag-1", provider: "antigravity" }),
      transitionRow({ operation: "same", toLogin: account("acct-secret-a") }),
    ].map(readTransition);
    const text = switchReport({ transitions, finished: new Map([["c-1", true]]), days: 7, untilMs: UNTIL, unreadable: 2 });
    expect(text).toContain("**Account switches, 2026-12-13 08:00 to 2026-12-20 08:00 UTC** (7 days, one backend's records)");
    expect(text).toContain("| Claude, terminal | 4 | 2 | 1 | 0 | 0 | 1 | 3 s / 5 h 0 min |");
    expect(text).toContain("| Claude, Chat | 0 | 0 | 0 | 0 | 0 | 0 | – |");
    expect(text).toContain("| Codex, terminal | 0 | 0 | 0 | 0 | 0 | 0 | – |");
    expect(text).toContain("| Codex, Chat | 2 | 1 | 0 | 1 | 0 | 0 | 0 s / 2 s |");
    expect(text).toContain("| antigravity, terminal | 1 | 1 | 0 | 0 | 0 | 0 | 2 s / 2 s |");
    expect(text).toContain("- `t-3` Claude, terminal, requested 2026-12-13 09:00, result after 5 h 0 min: **repair_required**, launch_failed (hmux_managed_conversation_writer_conflict)");
    expect(text).toContain("- `t-4` Claude, terminal, requested 2026-12-13 09:00: **admitted**, still admitted");
    expect(text).toContain("- `c-2` Codex, Chat, requested 2026-12-13 09:00, result after 0 s: **source_retained**, the record holds no reason");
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

  test("durations read as a person reads them", () => {
    expect([0, 89_000, 91_000, 89 * 60_000, 2 * HOUR + 5 * 60_000, 50 * HOUR].map(duration))
      .toEqual(["0 s", "89 s", "2 min", "89 min", "2 h 5 min", "2 d 2 h"]);
  });
});

describe("reading a backend's store", () => {
  const folders = [];
  afterEach(() => {
    for (const folder of folders.splice(0)) fs.rmSync(folder, { recursive: true, force: true });
  });

  /** A store with the tables the command reads, as a backend leaves them. */
  function store({ timeline = true } = {}) {
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), "account-switch-records-"));
    folders.push(folder);
    const file = path.join(folder, "application-state.sqlite3");
    const db = new DatabaseSync(file);
    db.exec(`CREATE TABLE agent_runtime_transitions (operation_id TEXT PRIMARY KEY, idempotency_key TEXT, agent_id TEXT,
      state TEXT, journal_revision INTEGER, record_json TEXT, created_at_ms INTEGER, updated_at_ms INTEGER)`);
    if (timeline) {
      db.exec(`CREATE TABLE agent_interaction_sessions (interaction_session_id TEXT PRIMARY KEY, agent_id TEXT);
        CREATE TABLE agent_timeline_rows (interaction_session_id TEXT, sequence INTEGER, body_json TEXT, created_at_ms INTEGER)`);
    }
    const insert = db.prepare(`INSERT INTO agent_runtime_transitions VALUES (?, ?, ?, ?, 3, ?, ?, ?)`);
    for (const row of [
      transitionRow({ operation: "old", requestedAt: START - HOUR }),
      transitionRow({ operation: "chat-done", from: "structured_protocol", requestedAt: START + HOUR }),
      transitionRow({ operation: "chat-idle", agent: "agent-secret-2", from: "structured_protocol", requestedAt: START + 2 * HOUR }),
    ]) {
      insert.run(row.operation_id, `key-${row.operation_id}`, row.agent_id, row.state, row.record_json, row.created_at_ms, row.updated_at_ms);
    }
    if (timeline) {
      db.exec(`INSERT INTO agent_interaction_sessions VALUES ('session-1', 'agent-secret-1'), ('session-2', 'agent-secret-2')`);
      const row = db.prepare("INSERT INTO agent_timeline_rows VALUES (?, ?, ?, ?)");
      row.run("session-1", 1, JSON.stringify({ type: "lifecycle", state: "turn_completed" }), START + 2 * HOUR);
      row.run("session-2", 1, JSON.stringify({ type: "lifecycle", state: "turn_started" }), START + 3 * HOUR);
      row.run("session-2", 2, JSON.stringify({ type: "lifecycle", state: "turn_completed" }), START);
    }
    db.close();
    return file;
  }

  test("opens the store read-only and finds whether each Chat finished a turn on its new login", () => {
    const db = openStoreReadOnly(store());
    try {
      expect(() => db.exec("DELETE FROM agent_runtime_transitions")).toThrow(/readonly/u);
      const records = readSwitchRecords(db, START);
      expect(records.transitions.map((t) => t.operation)).toEqual(["chat-done", "chat-idle"]);
      expect(records.finished).toEqual(new Map([["chat-done", true], ["chat-idle", false]]));
      expect(records.unreadable).toBe(0);
    } finally {
      db.close();
    }
  });

  test("a store without Chat turns leaves them unknown, and one without switch records is refused", () => {
    const db = openStoreReadOnly(store({ timeline: false }));
    try {
      expect(readSwitchRecords(db, START).finished.size).toBe(0);
    } finally {
      db.close();
    }
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), "account-switch-records-"));
    folders.push(folder);
    const file = path.join(folder, "empty.sqlite3");
    new DatabaseSync(file).close();
    const empty = openStoreReadOnly(file);
    try {
      expect(() => readSwitchRecords(empty, START)).toThrow("this store holds no switch records");
    } finally {
      empty.close();
    }
  });
});
