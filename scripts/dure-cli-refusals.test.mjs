import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it } from "vitest";
import { formatRefusalLines, inspectLocalRefusals, refusalsSince } from "../cli/lib/local-refusals.mjs";
import { refusalLink } from "../cli/lib/refusal-records.mjs";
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
    CREATE TABLE agent_spawn_receipts (operation_id TEXT PRIMARY KEY, idempotency_key TEXT, state TEXT, last_sequence INTEGER, created_at_ms INTEGER, receipt_json TEXT);
    CREATE TABLE agent_spawn_events (operation_id TEXT, sequence INTEGER, body_json TEXT, recorded_at_ms INTEGER);
    CREATE TABLE agent_runtime_transitions (operation_id TEXT PRIMARY KEY, agent_id TEXT, state TEXT, record_json TEXT, created_at_ms INTEGER)`);
  return {
    file,
    db,
    start(id, state, events, at = NOW - DAY, profile = "native_cli") {
      const all = [{ kind: "planned", plan: { agentId: "secret-agent" } }, ...events];
      db.prepare("INSERT INTO agent_spawn_receipts VALUES (?, ?, ?, ?, ?, ?)")
        .run(id, `key-${id}`, state, all.length, at, JSON.stringify({ plan: { launch: { interactionProfile: profile } } }));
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
    refusedBefore(...lines) {
      fs.mkdirSync(path.join(path.dirname(file), "logs"), { recursive: true });
      const text = lines.map((line) => (typeof line === "string" ? line : JSON.stringify({
        at: NOW - DAY, release: "0.3.82", operation: "start", stage: "plan", reason: "agent_spawn_project_not_found", askedBy: "unknown", ...line })));
      fs.writeFileSync(path.join(path.dirname(file), "logs", "refusals.jsonl"), `${text.join("\n")}\n`, { mode: 0o600 });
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

describe("counting starts refused before a record", () => {
  it("makes the link the backend writes", () => {
    // refusal_record/tests.rs has the same one.
    expect(refusalLink("key")).toBe("aa9332a108bf4a39354a7b6027154eca");
  });

  it("joins the tries of one request, and the start it became", async () => {
    const records = store();
    const link = refusalLink;
    records.start("planned-only", "applying", []);
    records.start("got-through", "succeeded", [prepared, { kind: "succeeded" }]);
    records.start("stopped-later", "retry_required", [failed("workspace_git_timeout")]);
    records.refusedBefore(
      { link: link("no-plan"), askedBy: "person" },
      { link: link("no-plan"), askedBy: "person" },
      { link: link("key-planned-only"), stage: "launch", askedBy: "agent" },
      { link: link("key-got-through"), at: NOW - 2 * DAY },
      { link: link("key-stopped-later"), at: NOW - 2 * DAY },
      { link: link("too-old"), at: NOW - 31 * DAY },
    );
    const counted = await records.count();
    expect(counted).toMatchObject({
      blockedActions: 4, rawRefusals: 6, nextTry: tries({ succeeded: 1, refused: 2, notObserved: 1 }),
      askedBy: { person: 1, agent: 1, unknown: 2 }, reliability: { eligible: 4, needsReview: 4 },
    });
    expect(counted.rows).toMatchObject([{ firstReason: "agent_spawn_project_not_found", release: "0.3.82", blockedActions: 4 }]);
    expect(formatRefusalLines(counted)).toContain("  asked_by: 1 person, 1 agent, 2 unknown");
  });

  it("keeps the journal's reason for a start it refused first", async () => {
    const records = store();
    records.start("first", "retry_required", [failed("workspace_git_timeout")], NOW - 2 * DAY);
    records.refusedBefore({ link: refusalLink("key-first") });
    expect((await records.count()).rows).toMatchObject([{
      firstReason: "workspace_git_timeout", release: "unknown", rawRefusals: 2, nextTry: tries({ refused: 1 }),
    }]);
  });

  it("takes a refused plan and the start it stopped for one refusal", async () => {
    const records = store();
    const link = refusalLink("new");
    records.refusedBefore({ link, stage: "preview", at: NOW - DAY - 1 }, { link });
    expect(await records.count()).toMatchObject({ blockedActions: 1, rawRefusals: 1, nextTry: tries({ notObserved: 1 }) });
  });

  it("counts no terminal plan that went on as a chat, and no retry of an older start as a new one", async () => {
    const records = store();
    const refused = { stage: "preview", reason: "provider_runtime_integration_unavailable" };
    records.start("chat", "succeeded", [prepared, { kind: "succeeded" }], NOW - DAY, "structured_protocol");
    records.start("older", "retry_required", [prepared], NOW - 31 * DAY);
    records.refusedBefore({ ...refused, link: refusalLink("key-chat") }, { link: refusalLink("key-older") });
    expect(await records.count()).toMatchObject({ blockedActions: 0, reliability: { eligible: 1, needsReview: 0 } });
    records.refusedBefore({ ...refused, link: refusalLink("no-chat-either") });
    expect(await records.count()).toMatchObject({ blockedActions: 1 });
  });

  it("names lines it can't read and prints nothing from them", async () => {
    const records = store();
    records.refusedBefore("{", { link: "secret", reason: "Secret said /home/secret" }, { link: "secret", release: "secret" });
    const counted = await records.count();
    expect(counted).toMatchObject({ blockedActions: 1, rows: [{ release: "unknown" }] });
    expect(counted.gaps).toContain("unreadable_records");
    expect(JSON.stringify(counted)).not.toMatch(/secret/iu);
  });
});

describe("counting refused messages", () => {
  const send = (more) => ({ operation: "send", stage: "delivery", reason: "agent_conversation_runtime_unavailable", ...more });
  const link = (id) => refusalLink(`send\0secret-session\0${id}`);

  it("finds what became of a refused message where the store keeps it", async () => {
    const records = store();
    records.refusedBefore(...["started", "queued", "after-steer", "unanswered", "queued-unanswered", "queued-refused", "refused-by-provider", "never"].map((id) => send({ link: link(id) })),
      send({ link: link("again"), askedBy: "person" }), send({ link: link("again"), at: NOW - DAY + 5 }));
    // Without these tables, as in an older store, nothing is known of a next try.
    expect(await records.count()).toMatchObject({ blockedActions: 9, nextTry: tries({ refused: 1, notObserved: 8 }) });
    records.db.exec(`
      CREATE TABLE agent_turn_effects (interaction_session_id TEXT, client_message_id TEXT, state TEXT, provider_receipt_json TEXT);
      CREATE TABLE agent_queued_turns (interaction_session_id TEXT, client_message_id TEXT);
      INSERT INTO agent_turn_effects VALUES
        ('secret-session', 'started', 'accepted', '{}'), ('secret-session', 'again', 'accepted', '{}'),
        ('secret-session', 'after-steer', 'failed', '{"errorCode":"turn_not_running"}'),
        ('secret-session', 'unanswered', 'failed', '{"errorCode":"agent_conversation_turn_unconfirmed"}'),
        ('secret-session', 'queued-unanswered', 'uncertain', NULL), ('secret-session', 'queued-refused', 'failed', '{}'),
        ('secret-session', 'refused-by-provider', 'failed', NULL), ('another', 'never', 'accepted', '{}');
      INSERT INTO agent_queued_turns VALUES ('secret-session', 'queued'), ('secret-session', 'after-steer-queued'),
        ('secret-session', 'queued-unanswered'), ('secret-session', 'queued-refused')`);
    const counted = await records.count();
    expect(counted).toMatchObject({
      blockedActions: 9, rawRefusals: 10, nextTry: tries({ succeeded: 3, refused: 2, unknown: 2, notObserved: 2 }),
      askedBy: { person: 1, agent: 0, unknown: 8 }, reliability: { eligible: 0, needsReview: 0 },
    });
    expect(counted.rows).toMatchObject([{ operation: "send", firstReason: "agent_conversation_runtime_unavailable", release: "0.3.82" }]);
    expect(JSON.stringify(counted)).not.toMatch(/secret/iu);
  });

  it("counts each message refused in a terminal by itself", async () => {
    const records = store();
    const refused = send({ reason: "agent_runtime_native_not_idle", askedBy: "person" });
    records.refusedBefore(refused, refused);
    const counted = await records.count();
    expect(counted).toMatchObject({ blockedActions: 2, rawRefusals: 2, nextTry: tries({ notObserved: 2 }) });
    expect(counted.gaps).not.toContain("unreadable_records");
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

describe("counting from a day on", () => {
  it("leaves out what was first asked before it, and never goes past 30 days", async () => {
    const records = store();
    records.start("before", "retry_required", [failed("workspace_git_timeout")], NOW - 3 * DAY);
    records.start("after", "retry_required", [failed("workspace_git_timeout")], NOW - DAY);
    records.start("too-old", "retry_required", [failed("workspace_git_timeout")], NOW - 31 * DAY);
    records.transition("move-before", "source_retained", { at: NOW - 3 * DAY });
    const since = NOW - 2 * DAY;
    const counted = await records.count({ since });
    expect(counted).toMatchObject({ blockedActions: 1, reliability: { eligible: 1 }, since: new Date(since).toISOString() });
    expect(formatRefusalLines(counted)).toContain(`  window: last 30 days, from ${counted.since}`);
    expect(await records.count({ since: NOW - 40 * DAY })).toMatchObject({ blockedActions: 3 });
    expect(await records.count()).not.toHaveProperty("since");
  });

  it("counts an account move that replaced a sleep or a failed wake from before it", async () => {
    const records = store();
    const before = { to: "secret-a", at: NOW - 3 * DAY };
    const move = (predecessorOperationId) => ({ record: { targetFailure: WRITER, predecessorOperationId } });
    records.transition("asleep", "superseded", { ...before, record: { deferredTarget: { state: "waiting" }, supersededByOperationId: "move-1" } });
    records.transition("move-1", "repair_required", move("asleep"));
    records.transition("wake", "superseded", { ...before, record: { deferredTarget: { state: "requested" }, targetFailure: WRITER } });
    records.transition("move-2", "repair_required", move("wake"));
    // The next try of an older move, and a move whose earlier record is gone.
    records.transition("refused", "superseded", { at: NOW - 3 * DAY, record: { targetFailure: WRITER } });
    records.transition("again", "repair_required", move("refused"));
    records.transition("unknown", "repair_required", move("gone"));
    expect(await records.count({ since: NOW - 2 * DAY })).toMatchObject({ blockedActions: 2, reliability: { eligible: 2, needsReview: 2 } });
  });

  it("leaves out the later tries of a request first refused before it", async () => {
    const records = store();
    const send = { operation: "send", stage: "delivery", reason: "agent_conversation_runtime_unavailable" };
    const both = (line) => [{ ...line, at: NOW - 3 * DAY }, { ...line, at: NOW - DAY }];
    records.start("planned-later", "retry_required", [failed("workspace_git_timeout")], NOW - DAY);
    records.refusedBefore(
      ...both({ ...send, link: "message" }), ...both({ link: "start" }), ...both({ link: refusalLink("key-planned-later") }),
      // Nothing ties these two together, so the later one counts.
      ...both({ ...send, link: undefined }),
    );
    const since = NOW - 2 * DAY;
    expect(await records.count({ since })).toMatchObject({ blockedActions: 1, rawRefusals: 1, reliability: { eligible: 0 } });
    expect(await records.count()).toMatchObject({ blockedActions: 5 });
  });

  it("takes a day, which begins at midnight here, or a time", () => {
    expect(refusalsSince([])).toBeUndefined();
    expect(refusalsSince(["--since", "2026-12-28"])).toBe(new Date(2026, 11, 28).getTime());
    expect(refusalsSince(["--since", "2026-12-28T09:30Z"])).toBe(Date.UTC(2026, 11, 28, 9, 30));
    for (const args of [["--since"], ["--since", "monday"], ["--since", "2026-13-40"], ["--since", "2026-02-31"], ["--since", "2026-12-28", "x"], ["x"]]) {
      expect(() => refusalsSince(args)).toThrow("--since");
    }
  });

  it("names each thing it doesn't count, and why", async () => {
    const lines = formatRefusalLines(await store().count());
    for (const gap of ["file_attachments", "server_connections", "disabled_buttons"]) {
      expect(lines.some((line) => line.startsWith(`    - ${gap}: `) && line.length > gap.length + 20)).toBe(true);
    }
    expect(lines.join("\n")).not.toContain("undefined");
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
    records.db.exec("INSERT INTO agent_spawn_receipts VALUES ('later', 'key-later', 'applying', 1, 0, '{}'); COMMIT");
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
