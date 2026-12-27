import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it } from "vitest";
import { formatRefusalLines, inspectLocalRefusals } from "../cli/lib/local-refusals.mjs";
import { createDiagnosticReport, evaluateDiagnosticCheck, formatDiagnosticReport } from "../cli/lib/runtime-diagnostics.mjs";

const NOW = Date.UTC(2026, 11, 27);
const DAY = 86_400_000;
const WRITER = { kind: "launch_failed", providerCode: "hmux_managed_conversation_writer_conflict" };
const login = (id) => ({ kind: "credential_reference", reference_id: id });
const folders = [];
const open = [];

afterEach(() => {
  for (const db of open.splice(0)) db.close();
  for (const folder of folders.splice(0)) fs.rmSync(folder, { recursive: true, force: true });
});

function emptyFile() {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), "dure-cli-refusals-"));
  folders.push(folder);
  return path.join(folder, "application-state.sqlite3");
}

/** A backend's store with the tables and columns the count reads; the writer stays open, as a running backend's does. */
function store() {
  const file = emptyFile();
  const db = new DatabaseSync(file);
  open.push(db);
  db.exec(`PRAGMA journal_mode = WAL;
    CREATE TABLE agent_spawn_receipts (operation_id TEXT PRIMARY KEY, state TEXT, last_sequence INTEGER, created_at_ms INTEGER);
    CREATE TABLE agent_spawn_events (operation_id TEXT, sequence INTEGER, body_json TEXT, recorded_at_ms INTEGER);
    CREATE TABLE agent_runtime_transitions (operation_id TEXT PRIMARY KEY, agent_id TEXT, state TEXT, record_json TEXT, created_at_ms INTEGER)`);
  return {
    file,
    db,
    start(id, state, events, at = NOW - DAY) {
      const all = [{ kind: "planned", plan: { agentId: "secret-agent" } }, ...events];
      db.prepare("INSERT INTO agent_spawn_receipts VALUES (?, ?, ?, ?)").run(id, state, all.length, at);
      all.forEach((body, index) => db.prepare("INSERT INTO agent_spawn_events VALUES (?, ?, ?, ?)")
        .run(id, index + 1, JSON.stringify(body), at));
    },
    transition(id, state, { record = {}, intent = {}, to = "secret-b", at = NOW - DAY, agent = "secret-agent" } = {}) {
      const body = {
        ...record,
        intent: {
          source: { providerId: "claude", interactionProfile: "native_cli", executionProfile: login("secret-a") },
          sourceAuthority: { generation: "secret-generation-1" },
          targetInteractionProfile: "native_cli",
          targetExecutionProfile: login(to),
          ...intent,
        },
      };
      db.prepare("INSERT INTO agent_runtime_transitions VALUES (?, ?, ?, ?, ?)").run(id, agent, state, JSON.stringify(body), at);
    },
    count: (options) => inspectLocalRefusals({ storePath: file, now: NOW, ...options }),
  };
}

const failed = (error_code, more = {}) => ({ kind: "stage_failed", stage: "worktree", attempt: 1, error_code, error_detail: "secret detail", ...more });
const retry = { kind: "retry_authorized", stage: "worktree", failed_attempt: 1 };
const prepared = { kind: "stage_prepared", attempt: 1 };
const tries = (more) => ({ succeeded: 0, refused: 0, unknown: 0, notObserved: 0, ...more });

describe("counting refused starts", () => {
  it("adds nothing for a preview, and one recovered refusal for a retry that got through", async () => {
    const records = store();
    records.start("preview", "applying", []);
    expect(await records.count()).toMatchObject({ blockedActions: 0, reliability: { eligible: 0 } });
    records.start("start", "succeeded", [prepared, failed("workspace_git_timeout"), retry, prepared, { kind: "succeeded" }]);
    const once = await records.count();
    expect(once).toMatchObject({ coverage: "partial", blockedActions: 1, rawRefusals: 1, nextTry: tries({ succeeded: 1 }) });
    expect(once.rows).toEqual([{
      operation: "start", firstReason: "workspace_git_timeout", release: "unknown",
      blockedActions: 1, rawRefusals: 1, nextTry: tries({ succeeded: 1 }),
    }]);
    expect(await records.count()).toEqual(once);
  });

  it("reports the first retry, whatever came later", async () => {
    const records = store();
    records.start("refused-again", "succeeded", [failed("a_first"), retry, failed("b_second"), retry, { kind: "succeeded" }]);
    records.start("under-way", "inspect_before_retry", [failed("a_first"), retry, prepared]);
    records.start("left", "retry_required", [failed("a_first")]);
    const { rows, rawRefusals, blockedActions, nextTry } = await records.count();
    expect(nextTry).toEqual(tries({ refused: 1, unknown: 1, notObserved: 1 }));
    expect({ blockedActions, rawRefusals, rows: rows.length }).toEqual({ blockedActions: 3, rawRefusals: 4, rows: 1 });
  });

  it("keeps an uncertain delivery apart from a refusal, and a wait for the person apart from a mistake", async () => {
    const records = store();
    const prompt = { stage: "prompt_delivery", may_have_written: true };
    records.start("uncertain", "prompt_delivery_uncertain", [failed("prompt_delivery_unknown", prompt)]);
    records.start("no-answer", "prompt_delivery_uncertain", [prepared]);
    records.start("not-written", "retry_required", [failed("prompt_not_ready", { ...prompt, may_have_written: false })]);
    records.start("sign-in", "prompt_delivery_uncertain", [failed("agent_spawn_prompt_behind_login", prompt)]);
    const counted = await records.count();
    expect(counted).toMatchObject({ blockedActions: 2, uncertainOutcomes: 2 });
    expect(counted.rows.map((row) => row.firstReason).sort()).toEqual(["agent_spawn_prompt_behind_login", "prompt_not_ready"]);
    expect(counted.reliability).toEqual({ eligible: 4, confirmedMistakes: 0, needsReview: 1, rate: null });
  });

  it("names the check that stopped a start after the person's answer", async () => {
    const records = store();
    const waited = [failed("agent_spawn_waiting_for_folder_trust"), retry];
    records.start("answered", "retry_required", [...waited, failed("claude_credential_unavailable")]);
    const counted = await records.count();
    expect(counted.rows).toMatchObject([{ firstReason: "claude_credential_unavailable", rawRefusals: 1, nextTry: tries({ notObserved: 1 }) }]);
    expect(counted.reliability).toMatchObject({ eligible: 1, needsReview: 1 });
  });

  it("takes a discarded start for no refusal, and a discarded preview for no start", async () => {
    const records = store();
    const discarded = [prepared, failed("agent_spawn_discarded"), { kind: "terminated", outcome: "failed", error_code: "agent_spawn_discarded" }];
    records.start("preview", "failed", discarded);
    expect(await records.count()).toMatchObject({ blockedActions: 0, reliability: { eligible: 0 } });
    records.start("begun", "failed", [prepared, { kind: "stage_committed", attempt: 1 }, ...discarded]);
    records.start("refused", "failed", [failed("workspace_git_timeout"), retry, ...discarded]);
    expect(await records.count()).toMatchObject({
      blockedActions: 1, rawRefusals: 1, nextTry: tries({ unknown: 1 }), reliability: { eligible: 2, needsReview: 1 },
    });
  });
});

describe("counting refused moves, restarts and sleeps", () => {
  it("joins a retry to the refused try its record names, and nothing else", async () => {
    const records = store();
    records.transition("one", "superseded", { record: { targetFailure: WRITER, supersededByOperationId: "two" } });
    records.transition("two", "superseded", { record: { targetFailure: WRITER, predecessorOperationId: "one", supersededByOperationId: "three" } });
    records.transition("three", "committed", { record: { predecessorOperationId: "two" } });
    records.transition("separate", "committed");
    records.transition("kept", "source_retained", { record: { retainedReason: "agent_working" } });
    records.transition("kept-old", "source_retained");
    const counted = await records.count();
    expect(counted).toMatchObject({ blockedActions: 3, rawRefusals: 4, nextTry: tries({ refused: 1, notObserved: 2 }) });
    expect(counted.rows.map((row) => [row.operation, row.firstReason])).toEqual([
      ["account_move", WRITER.providerCode], ["account_move", "agent_working"], ["account_move", "unknown"],
    ]);
    expect(counted.reliability).toMatchObject({ eligible: 4, needsReview: 3 });
  });

  it("doesn't call a switch of a sleeping agent a refusal, nor a retry of an older action a new one", async () => {
    const records = store();
    records.transition("asleep", "superseded", { to: "secret-a", record: { deferredTarget: { state: "waiting" }, supersededByOperationId: "switch" } });
    records.transition("switch", "committed", { record: { predecessorOperationId: "asleep" } });
    records.transition("before", "superseded", { at: NOW - 31 * DAY, record: { targetFailure: WRITER, supersededByOperationId: "after" } });
    records.transition("after", "repair_required", { record: { targetFailure: WRITER, predecessorOperationId: "before" } });
    expect(await records.count()).toMatchObject({ blockedActions: 0, sleep: { rawRefusals: 0 }, reliability: { eligible: 1 } });
  });

  it("counts an account move that replaces a failed wake as a request of its own", async () => {
    const records = store();
    records.transition("wake", "superseded", { to: "secret-a", record: {
      deferredTarget: { state: "requested" }, targetFailure: WRITER, supersededByOperationId: "move" } });
    records.transition("move", "repair_required", { record: { targetFailure: WRITER, predecessorOperationId: "wake" } });
    const counted = await records.count();
    expect(counted).toMatchObject({ blockedActions: 2, rawRefusals: 2, nextTry: tries({ refused: 1, notObserved: 1 }) });
    expect(counted.reliability).toMatchObject({ eligible: 1, needsReview: 1 });
  });

  it("counts a kept sleep once while its source, activity and reason stay, and a failed wake as a reopen", async () => {
    const records = store();
    const sleep = (revision) => ({
      to: "secret-a", record: { deferredTarget: { state: "waiting" }, retainedReason: "agent_working" },
      intent: { sourceStopPolicy: { preserve_observed: { runtimeRevision: revision, observedThroughOutputSeq: 1 } } },
    });
    records.transition("s1", "source_retained", sleep(1));
    records.transition("s2", "source_retained", sleep(1));
    records.transition("s3", "source_retained", sleep(2));
    records.transition("s4", "source_stopped", sleep(3));
    records.transition("wake", "repair_required", { to: "secret-a", record: { deferredTarget: { state: "requested" }, targetFailure: WRITER } });
    records.transition("restart", "repair_required", { to: "secret-a", record: { targetFailure: WRITER } });
    const counted = await records.count();
    expect(counted.sleep).toEqual({ rawRefusals: 3, continuingRefusals: 2 });
    expect(counted.rows.map((row) => row.operation).sort()).toEqual(["reopen", "restart"]);
    expect(counted.reliability).toMatchObject({ eligible: 0, needsReview: 0 });
  });
});

describe("a store that can't be counted", () => {
  it("says why and gives no counts", async () => {
    const missing = emptyFile();
    expect(await inspectLocalRefusals({ storePath: missing })).toMatchObject({ coverage: "unavailable", gaps: ["no_store"] });
    expect(fs.existsSync(missing)).toBe(false);
    const old = emptyFile();
    new DatabaseSync(old).exec("CREATE TABLE agents (agent_id TEXT)");
    expect(await inspectLocalRefusals({ storePath: old })).toMatchObject({ gaps: ["unsupported_store"] });
    const broken = emptyFile();
    fs.writeFileSync(broken, "not a database, but long enough to be read as the header of one\n".repeat(20));
    const unread = await inspectLocalRefusals({ storePath: broken });
    expect(unread).toMatchObject({ gaps: ["store_unreadable"] });
    expect(unread.blockedActions).toBeUndefined();
  });

  it("gives up on a locked store and leaves its writer alone", async () => {
    const records = store();
    records.db.exec("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE");
    expect(await records.count({ timeout: 10 })).toMatchObject({ coverage: "unavailable", gaps: ["store_locked"] });
    records.db.exec("INSERT INTO agent_spawn_receipts VALUES ('later', 'applying', 1, 0); COMMIT");
    expect(await records.count()).toMatchObject({ coverage: "partial" });
  });

  it("names records it can't read", async () => {
    const records = store();
    records.db.exec(`INSERT INTO agent_runtime_transitions VALUES ('bad', 'a', 'committed', '{', ${NOW - DAY})`);
    expect((await records.count()).gaps).toContain("unreadable_records");
  });
});

describe("the refusals in dure diagnostics", () => {
  const report = (refusals) => createDiagnosticReport({
    cli: { packageVersion: "0.3.81", pathMatchesCurrent: true, invokedAs: "dure" },
    app: { state: "running", packageVersion: "0.3.81", compatibility: { state: "available", mode: "current" } },
    hmux: { compatible: true },
    refusals,
  });

  it("prints counts and codes only, and changes neither health nor the check", async () => {
    const records = store();
    records.start("secret-operation", "retry_required", [failed("workspace_git_timeout")]);
    records.start("secret-prose", "retry_required", [failed("Secret said /home/secret")]);
    records.transition("secret-switch", "source_retained", { record: { retainedReason: "agent_working" } });
    const refusals = await records.count();
    const withCounts = report(refusals);
    const text = formatDiagnosticReport(withCounts);
    expect(text).toContain("  - start workspace_git_timeout: 1 blocked; next try 0 succeeded, 0 refused, 0 unknown, 1 not observed");
    expect(text).toContain("  - start unknown: 1 blocked");
    expect(text).toContain("  starts_and_account_moves: 3, 3 to review, 0 confirmed mistakes, rate unknown");
    expect(`${text}${JSON.stringify(refusals)}`).not.toMatch(/secret/iu);
    const without = report(null);
    expect([withCounts.status, withCounts.issues]).toEqual([without.status, without.issues]);
    const required = ["app", "hmux", "path"];
    expect(evaluateDiagnosticCheck(withCounts, required)).toEqual(evaluateDiagnosticCheck(without, required));
    expect(without).not.toHaveProperty("refusals");
  });

  it("shows no zeros when nothing could be counted", () => {
    expect(formatRefusalLines({ windowDays: 30, coverage: "unavailable", gaps: ["store_locked"] }))
      .toEqual(["refusals:", "  window: last 30 days", "  coverage: unavailable", "  reason: store_locked"]);
  });
});
