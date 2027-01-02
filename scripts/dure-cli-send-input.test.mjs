import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { formatDureSendHeader } from "../cli/lib/contracts/dure-send-header.mjs";
import { savedClientPresentation, savedPane, writeRegistry } from "./lib/dure-session-test-fixture.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const cleanups = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

const structuredProfile = { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "interaction-1" };

async function fixture({ refused = false, refusal = { code: "stale_generation", message: "stale_generation" }, structured = false, wrongReceipt = false, panelId = "agent:agent-1", lostResponse = false, omitPaneId = false, inputPatch = {}, appCapabilities = ["hmux.input.draft_guard_v1"], unguardedHost = false, otherAgents = [], clientPresentation, environment = {} } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-send-input-"));
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  const requests = [];
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    const payload = JSON.parse(body);
    requests.push({ path: request.url, authorization: request.headers.authorization, payload });
    if (lostResponse) { response.destroy(); return; }
    response.writeHead(refused ? 409 : 200, { "Content-Type": "application/json" });
    // A draft-guarded write is one Host record shared by text and submit; a
    // Host without the guard answers a guarded request with ordinary records.
    const guarded = payload.draftGuardWaitMs !== undefined;
    const atomic = guarded && !unguardedHost;
    response.end(JSON.stringify(refused
      ? { ok: false, error: refusal }
      : structured ? { ok: true, input: {
        agentId: "agent-1", name: "worker", ...(omitPaneId ? {} : { panelId }),
        sessionId: wrongReceipt ? "wrong-interaction" : "interaction-1", enter: payload.enter,
        byteLength: Buffer.byteLength(payload.text, "utf8") + Number(payload.enter),
        receipt: { kind: "structured_chat", delivery: "drafted" },
        ...inputPatch,
      } } : { ok: true, input: {
        sessionId: "session-1", workspaceId: "workspace-1",
        receipt: { terminalEpoch: "epoch-1",
          // An Enter on its own carries no text record.
          text: payload.text ? { recordId: "41", state: "written_to_pty" } : null,
          submit: payload.enter ? { recordId: atomic ? "41" : "42", state: "written_to_pty" } : null,
          ...(atomic ? { atomic: true } : {}),
          ...(guarded ? { draftGuarded: atomic } : {}) },
      } }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  cleanups.push(() => new Promise((resolve) => server.close(resolve)));
  writeFileSync(join(root, "server.json"), JSON.stringify({ port: server.address().port, token: "fixture-token", capabilities: appCapabilities }));
  writeRegistry(root, [{ id: "agent-1", name: "worker", project: "fixture", sessionId: "session-1",
    ...(structured ? { interactionProfile: structuredProfile } : {
      runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local",
        sessionId: "session-1", workspaceId: "workspace-1" },
    }) }, ...otherAgents], clientPresentation);
  const runCommand = (command, args, stdin = "") => new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [cli, command, ...args], {
      env: { PATH: process.env.PATH, HOME: root, DURE_HOME: root,
        DURE_APP_CHANNEL: "stable", DURE_HMUX_BIN: join(root, "no-hmux"),
        HMUX_DISCOVERY_ROOT: join(root, "discovery"), ...environment },
      stdio: ["pipe", "pipe", "pipe"], timeout: 10_000,
    });
    let stdout = "", stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.stdin.on("error", (error) => { if (error.code !== "EPIPE") reject(error); });
    child.on("error", reject);
    child.on("close", (code) => resolve({ code, stdout, stderr }));
    child.stdin.end(stdin);
  });
  const run = (args, stdin) => runCommand("send", args, stdin);
  const enter = (args) => runCommand("enter", args);
  return { root, run, enter, requests };
}

// The CLI under test runs outside any managed Session.
const HEADER = `${formatDureSendHeader()} `;

/** The dure.send/v1 report a failed --json send printed on stdout: the
 * sentence it printed on stderr, and what it says reached the target. */
function failedReport(result, deliveryState) {
  const report = JSON.parse(result.stdout);
  expect(report).toMatchObject({ apiVersion: "dure.send/v1", ok: false, error: { deliveryState } });
  expect(result.stderr).toContain(report.error.message);
  return report.error;
}

describe("scriptable dure send input", () => {
  it("routes Chat drafts through the app broker", async () => {
    const { run, requests } = await fixture({ structured: true });
    const text = "  캡처 설명\n검토 후 수정해 주세요.\n";
    const result = await run(["worker", "--stdin", "--json", "--idempotency-key", "chat-input-1", "--window-label", "win-100-2", "--no-enter"], text);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(requests).toEqual([{ path: "/agent/input", authorization: "Bearer fixture-token", payload: {
      name: "agent-1", sessionId: "session-1",
      expectedInteractionProfile: structuredProfile, text: HEADER + text, enter: false,
      idempotencyKey: "chat-input-1", windowLabel: "win-100-2",
    } }]);
    expect(JSON.parse(result.stdout)).toEqual({ apiVersion: "dure.send/v1", ok: true,
      target: { agentId: "agent-1", sessionId: "interaction-1" },
      receipt: { kind: "structured_chat", delivery: "drafted" },
      timeline: { stage: "drafted", queuedAtMs: null,
        wake: { state: "untracked", atMs: null, reasonCode: "draft_not_submitted" },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null },
    });
    expect(result.stdout).not.toContain(text);
  });

  it.each(["pane:stable-slot", "launcher:previous", "agent:previous"])("accepts the actual draft pane receipt %s without guessing a pane target", async (panelId) => {
    const { run, requests } = await fixture({ structured: true, panelId });
    const result = await run(["worker", "--no-enter", "--json", "draft"]);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(requests).toHaveLength(1);
    expect(requests[0].payload).not.toHaveProperty("targetPanelId");
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: true, receipt: { delivery: "drafted" } });
  });

  it.each([["--window-label", "main"], []])("never submits Chat through the app when the backend is missing (%s)", async (...flags) => {
    const { run, requests } = await fixture({ structured: true, refused: true,
      refusal: { code: "hmux_input_failed", message: "agent_chat_page_unavailable" } });
    const result = await run(["worker", "--json", "--idempotency-key", "submit-1", ...flags, "hello"]);
    expect(result.code).not.toBe(0);
    expect(failedReport(result, "not_sent").message).toContain("Nothing was sent.");
    expect(requests).toEqual([]);
  });

  it.each([
    { agentId: "other-agent" },
    { sessionId: "other-conversation" },
    { enter: true },
    { byteLength: 0 },
    { receipt: { kind: "terminal", delivery: "sent" } },
    { receipt: { kind: "structured_chat", delivery: "sent" } },
    { receipt: { kind: "structured_chat", delivery: "unknown" } },
  ])("does not accept a mismatched draft receipt or retry it: %j", async (inputPatch) => {
    const { run, requests } = await fixture({ structured: true, inputPatch });
    const result = await run(["worker", "--no-enter", "--json", "--idempotency-key", "submit-conflict", "hello"]);
    expect(result.code).not.toBe(0);
    expect(failedReport(result, "outcome_unknown").code).toBe("dure_send_receipt_invalid");
    expect(result.stderr).toContain("structured input receipt");
    expect(result.stderr).toContain("submit-conflict");
    expect(requests).toHaveLength(1);
  });

  it.each([undefined, null, "", 42])("refuses a missing or malformed draft pane receipt %s without retry", async (panelId) => {
    const { run, requests } = await fixture({ structured: true, panelId, omitPaneId: panelId === undefined });
    const result = await run(["worker", "--no-enter", "--json", "draft"]);
    expect(result.code).not.toBe(0);
    expect(failedReport(result, "outcome_unknown").code).toBe("dure_send_receipt_invalid");
    expect(result.stderr).toContain("structured input receipt");
    expect(requests).toHaveLength(1);
  });

  it("does not retry an uncertain draft after the HTTP response is lost", async () => {
    const { run, requests } = await fixture({ structured: true, lostResponse: true });
    const result = await run(["worker", "--no-enter", "--json", "--idempotency-key", "lost-receipt", "message"]);
    expect(result.code).not.toBe(0);
    failedReport(result, "outcome_unknown");
    expect(result.stderr).toContain("lost-receipt");
    expect(requests).toHaveLength(1);
  });

  it("reports an uncertain structured receipt without retrying or claiming success", async () => {
    const { run, requests } = await fixture({ structured: true, wrongReceipt: true });
    const result = await run(["worker", "--no-enter", "--json", "draft"]);
    expect(result.code).not.toBe(0);
    expect(failedReport(result, "outcome_unknown").code).toBe("dure_send_receipt_invalid");
    expect(result.stderr).toContain("structured input receipt");
    expect(requests).toHaveLength(1);
  });

  it("retains a structured broker refusal without retrying", async () => {
    const { run, requests } = await fixture({ structured: true, refused: true });
    const result = await run(["worker", "--no-enter", "--json", "draft"]);
    expect(result.code).not.toBe(0);
    expect(failedReport(result, "outcome_unknown").code).toBe("stale_generation");
    expect(result.stderr).toContain("stale_generation");
    expect(requests).toHaveLength(1);
  });

  it("leaves a Chat draft for the person to submit", async () => {
    const { enter, requests } = await fixture({ structured: true });
    const result = await enter(["worker"]);
    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain("review it in the app and choose Send");
    expect(requests).toEqual([]);
  });

  it.each(["file", "stdin"])("preserves exact %s text and emits a delivery receipt", async (source) => {
    const { root, run, requests } = await fixture();
    const text = "\uFEFF  한글 👋\r\n--help --no-enter\n$HOME `literal`\n\n";
    const file = join(root, "prompt.txt");
    writeFileSync(file, text);
    const args = source === "file" ? ["--file", file] : ["--stdin"];
    const result = await run(["worker", ...args, "--json", "--idempotency-key", "send-1"], text);

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(requests).toEqual([{ path: "/hmux/input", authorization: "Bearer fixture-token", payload: {
      target: { schemaVersion: 1, targetPanelId: "agent:agent-1", hostId: "local",
        sessionId: "session-1", workspaceId: "workspace-1" },
      text: HEADER + text, enter: true, idempotencyKey: "send-1", draftGuardWaitMs: 30_000,
    } }]);
    expect(JSON.parse(result.stdout)).toEqual({ apiVersion: "dure.send/v1", ok: true,
      target: { agentId: "agent-1", sessionId: "session-1", workspaceId: "workspace-1" },
      receipt: { terminalEpoch: "epoch-1", text: { recordId: "41", state: "written_to_pty" },
        submit: { recordId: "41", state: "written_to_pty" }, atomic: true, draftGuarded: true },
      timeline: { stage: "untracked", queuedAtMs: null,
        wake: { state: "untracked", atMs: null, reasonCode: null },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null },
    });
    expect(result.stdout).not.toContain("literal");
  });

  it("does not submit or trim whitespace with --no-enter", async () => {
    const { run, requests } = await fixture();
    const result = await run(["worker", "--stdin", "--no-enter", "--json"], " \n\t");
    expect(result.code).toBe(0);
    expect(requests[0].payload).toMatchObject({ text: `${HEADER} \n\t`, enter: false });
    expect(JSON.parse(result.stdout).receipt.submit).toBeNull();
  });

  it.each([
    ["--stdin", "literal"], ["--file", "missing", "literal"],
    ["--stdin", "--file", "missing"], ["--stdin", "--stdin"],
    ["--file", "first", "--file", "second"], ["--file"],
    ["--file", "--json"],
  ])("rejects conflicting or missing sources before delivery: %j", async (...args) => {
    const { run, requests } = await fixture();
    const result = await run(["worker", ...args], "input");
    expect(result.code).not.toBe(0);
    expect(requests).toEqual([]);
  });

  it.each(["", Buffer.from([0xff]), "a".repeat(64 * 1024 + 1)])(
    "rejects empty, invalid UTF-8, or oversized stdin without delivering a prefix",
    async (input) => {
      const { run, requests } = await fixture();
      const result = await run(["worker", "--stdin"], input);
      expect(result.code).not.toBe(0);
      expect(requests).toEqual([]);
    },
  );

  it("preserves literal source-option names after --", async () => {
    const { run, requests } = await fixture();
    const result = await run(["worker", "--", "--stdin --file --json"]);
    expect(result.code).toBe(0);
    expect(requests[0].payload.text).toBe(`${HEADER}--stdin --file --json`);
  });

  it.each([["--help"], ["-h"], ["--json", "--help"]])("prints the usage instead of sending %s %s", async (...args) => {
    const { run, requests } = await fixture();
    const result = await run(["worker", ...args]);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("Usage: dure send <name> [options] [--] <text...>");
    expect(requests).toEqual([]);
  });

  it("refuses a mistyped option before the recipient without looking it up", async () => {
    const { run, requests } = await fixture();
    const result = await run(["--trak", "worker", "hi", "--json"]);
    expect(result.code).toBe(2);
    expect(failedReport(result, "not_sent").message).toContain("Unknown flag --trak. Did you mean --track?");
    expect(requests).toEqual([]);
  });

  it("says where the recipient goes when a send names it with --to", async () => {
    const { run, requests } = await fixture();
    for (const args of [["--to", "worker", "run the tests"], ["worker", "--to", "other", "hi"], ["--to=worker", "hi"]]) {
      const result = await run([...args, "--json"]);
      expect(result.code, args.join(" ")).toBe(2);
      expect(failedReport(result, "not_sent").message).toBe('dure send takes no --to: the recipient is the first word, ' +
        'as in dure send worker "text". To send --to as text, put it after --. Nothing was sent.');
    }
    expect(requests).toEqual([]);
  });

  it("refuses a missing retry key before pressing Enter", async () => {
    const { enter, requests } = await fixture();
    const result = await enter(["worker", "--idempotency-key"]);
    expect(requests).toEqual([]);
    expect(result.code).toBe(2);
    expect(result.stderr).toContain("--idempotency-key needs a nonempty key.");
  });

  it.each([[[]], [[""]], [["--no-enter"]], [["--from", "lead", "today"]]])("refuses a missing retry key before sending (%j)", async (value) => {
    const { run, requests } = await fixture();
    const result = await run(["worker", "--json", "run tests", "--idempotency-key", ...value]);
    expect(requests).toEqual([]);
    expect(result.code).toBe(2);
    expect(failedReport(result, "not_sent").message).toContain("--idempotency-key needs a nonempty key.");
  });

  it("refuses a Session deadline before sending a shortened message to a named agent", async () => {
    const { run, requests } = await fixture();
    const result = await run(["worker", "--json", "run", "tests", "--deadline-ms", "5000"]);
    expect(requests).toEqual([]);
    expect(result.code).toBe(2);
    expect(failedReport(result, "not_sent").message).toContain("--deadline-ms");
    expect((await run(["worker", "--", "run", "tests", "--deadline-ms", "5000"])).code).toBe(0);
    expect(requests[0].payload.text).toBe(`${HEADER}run tests --deadline-ms 5000`);
  });

  it("explains where --parent goes when used as the recipient", async () => {
    const { run, requests } = await fixture();
    const result = await run(["--parent", "text"]);
    expect(requests).toEqual([]);
    expect(result.code).toBe(2);
    expect(result.stderr).toContain("--parent goes right after --to-client");
  });

  it.each(["--project", "--parent"])("refuses %s before send can deliver a shortened message", async (flag) => {
    const { run, requests } = await fixture();
    const message = ["run tests", flag, "api"];
    const result = await run(["worker", "--json", ...message]);
    expect(requests.map(({ payload }) => payload.text)).toEqual([]);
    expect(result.code).toBe(2);
    expect(failedReport(result, "not_sent").message).toContain(
      flag === "--parent" ? "--parent goes right after --to-client" : `Unknown flag ${flag}.`,
    );

    expect((await run(["worker", "--", flag, "api"])).code).toBe(0);
    expect(requests[0].payload.text).toBe(`${HEADER}${flag} api`);
  });

  it("refuses unknown flags anywhere in the message unless they follow --", async () => {
    const { run, requests } = await fixture();
    const refused = await run(["worker", "--json", "--version"]);
    expect(refused.code).toBe(2);
    expect(failedReport(refused, "not_sent").message).toContain("--version reads as an option, not a message");
    expect(requests).toEqual([]);

    for (const args of [["--version", "fails"], ["fix it", "--trak"], ["--from=Fix phone", "hi"], ["hi", "-w=phone"]]) {
      const result = await run(["worker", "--json", ...args]);
      expect(result.code).toBe(2);
      const error = failedReport(result, "not_sent");
      expect(error.message).toContain("after -- or quote it inside the message");
      if (args.includes("--trak")) expect(error.message).toContain("Did you mean --track?");
      expect(requests).toEqual([]);
    }
    for (const args of [["--", "--version"], ["--version prints what?"], ["--dry-run=false should be the default"], ["--", "--version", "fails"]]) {
      expect(await run(["worker", ...args])).toMatchObject({ code: 0 });
      expect(requests.pop().payload.text).toBe(HEADER + args.filter((arg) => arg !== "--").join(" "));
    }
  });

  it.each(["missing", "directory", "invalid-utf8", "oversized", "empty"])(
    "rejects a %s file without contacting the input broker", async (kind) => {
      const { root, run, requests } = await fixture();
      const file = kind === "directory" ? root : join(root, "prompt.txt");
      if (kind === "invalid-utf8") writeFileSync(file, Buffer.from([0xff]));
      if (kind === "oversized") writeFileSync(file, "한".repeat(22_000));
      if (kind === "empty") writeFileSync(file, "");
      const result = await run(["worker", "--file", file]);
      expect(result.code).not.toBe(0);
      expect(requests).toEqual([]);
    },
  );

  it("accepts exactly 64 KiB with the header without silently truncating input", async () => {
    const { run, requests } = await fixture();
    const text = "a".repeat(64 * 1024 - Buffer.byteLength(HEADER));
    const result = await run(["worker", "--stdin", "--no-enter"], text);
    expect(result.code).toBe(0);
    expect(requests[0].payload.text).toBe(HEADER + text);
  });

  it("refuses text that the header would push past 64 KiB before delivery", async () => {
    const { run, requests } = await fixture();
    const result = await run(["worker", "--stdin", "--no-enter"], "a".repeat(64 * 1024));
    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain("Input text with its dure send header exceeds 64 KiB. Nothing was sent.");
    expect(requests).toEqual([]);
  });

  it("sends ordinary input through an app that predates the guard and warns", async () => {
    const { run, requests } = await fixture({ appCapabilities: [] });
    const result = await run(["worker", "--json", "lane report"]);
    expect(result.code).toBe(0);
    expect(requests).toHaveLength(1);
    expect(requests[0].payload).not.toHaveProperty("draftGuardWaitMs");
    expect(result.stderr).toContain("dure send: warning: worker was sent without waiting");
    expect(result.stderr).toContain("Restart the updated Dure app");
    expect(result.stderr).not.toContain("hmux_input_draft_guard_unavailable");
    expect(JSON.parse(result.stdout).receipt).not.toHaveProperty("atomic");
  });

  it("warns when a session's Host answers a guarded send with ordinary input", async () => {
    const { run, requests } = await fixture({ unguardedHost: true });
    const result = await run(["worker", "--json", "lane report"]);
    expect(result.code).toBe(0);
    expect(requests[0].payload.draftGuardWaitMs).toBe(30_000);
    expect(result.stderr).toContain("its Hmux runtime predates draft-guarded input");
    expect(result.stderr).toContain("Restart that session");
    expect(JSON.parse(result.stdout).receipt).toMatchObject({
      text: { recordId: "41" }, submit: { recordId: "42" }, draftGuarded: false,
    });
  });

  // The app's route guards the whole draft or nothing, so --ignore-draft goes
  // through it as ordinary input, and says it may answer an open dialog.
  it.each([
    [[], "the running Dure app predates draft-guarded input; restart the updated Dure app"],
    [undefined, "input through the Dure app writes --ignore-draft as typed"],
  ])("sends --ignore-draft through the app as ordinary input with a warning (app capabilities %j)", async (appCapabilities, cause) => {
    const { run, requests } = await fixture(appCapabilities ? { appCapabilities } : {});
    const result = await run(["worker", "--ignore-draft", "--json", "lane report"]);
    expect(result.code).toBe(0);
    expect(requests[0].payload).not.toHaveProperty("draftGuardWaitMs");
    expect(result.stderr).toContain("dure send: warning: worker was sent as ordinary input, which an open question");
    expect(result.stderr).toContain(cause);
    expect(JSON.parse(result.stdout).receipt).not.toHaveProperty("atomic");
  });

  it("reports a broker draft refusal as not written with guidance and no retry", async () => {
    const { run, requests } = await fixture({ refused: true, refusal: {
      code: "hmux_input_draft_pending",
      message: "the target terminal has unsubmitted input from its user; nothing was written",
      deliveryState: "not_written",
    } });
    const result = await run(["worker", "--draft-wait", "3", "lane report"]);
    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain("hmux_input_draft_pending");
    expect(result.stderr).toContain("after waiting 3s");
    expect(result.stderr).toContain("presses Enter");
    expect(result.stderr).toContain("question or approval prompt");
    expect(result.stderr).toContain("--track");
    // The override is named with its cost, never offered as the routine retry.
    expect(result.stderr).toContain("--ignore-draft writes over the user's draft; a current local session still holds it for a prompt, a dialog or what their Enter opened, but through the Dure app");
    expect(result.stderr).not.toContain("resend with --ignore-draft");
    expect(result.stderr).not.toContain("--no-enter");
    expect(requests).toHaveLength(1);
    expect(requests[0].payload.draftGuardWaitMs).toBe(3_000);
  });

  it("reports a broker draft refusal as JSON that says nothing was sent", async () => {
    const { run, requests } = await fixture({ refused: true, refusal: {
      code: "hmux_input_draft_pending",
      message: "the target terminal has unsubmitted input from its user; nothing was written",
      deliveryState: "not_written",
    } });
    const result = await run(["worker", "--draft-wait", "0", "--json", "lane report"]);
    expect(result.code).toBe(1);
    expect(failedReport(result, "not_sent").code).toBe("hmux_input_draft_pending");
    expect(requests).toHaveLength(1);
  });

  // An old record in another project shares the live Agent's name (#1112).
  const binding = (sessionId, workspaceId) => ({ runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId, workspaceId });
  const namesake = { id: "agent-stale", name: "worker", project: "other", sessionId: "agent-stale",
    runtimeBinding: binding("agent-stale", "proj-other") };
  const lead = { id: "agent-lead", name: "lead", project: "fixture", sessionId: "session-lead",
    runtimeBinding: binding("session-lead", "workspace-lead") };

  // Without a backend here, how each runs now cannot be read.
  it("refuses a name Agents in several projects share, names each by project/name, and its last line says so", async () => {
    const { run, requests } = await fixture({ otherAgents: [namesake] });
    const result = await run(["worker", "hello"]);
    expect(result).toMatchObject({ code: 1, stdout: "" });
    expect(result.stderr.trimEnd().split("\n")).toEqual([
      "2 Agents match worker. Retry with one of them:",
      "  worker\tfixture\tunavailable", "    dure send fixture/worker",
      "  worker\tother\tunavailable", "    dure send other/worker",
      "Nothing was sent.",
    ]);
    expect(requests).toEqual([]);
  });

  // project/name is the same for both, so it cannot select either (#2454).
  it("names Agents that share a project and a name by Agent ID, for dure send and dure enter", async () => {
    const twin = { id: "agent-twin", name: "worker", project: "fixture", sessionId: "session-twin",
      runtimeBinding: binding("session-twin", "workspace-1") };
    const { run, enter, requests } = await fixture({ otherAgents: [twin] });
    const sent = await run(["fixture/worker", "hello"]);
    expect(sent).toMatchObject({ code: 1, stdout: "" });
    expect(sent.stderr).toBe("2 Agents match fixture/worker. Retry with one of them:\n" +
      "  worker\tfixture\tunavailable\n    dure send agent-1\n" +
      "  worker\tfixture\tunavailable\n    dure send agent-twin\nNothing was sent.\n");
    const entered = await enter(["worker"]);
    expect(entered).toMatchObject({ code: 1, stdout: "" });
    expect(entered.stderr.trimEnd().split("\n")).toEqual([
      "2 Agents match worker. Retry with one of them:",
      "  worker\tfixture\tunavailable", "    dure enter agent-1",
      "  worker\tfixture\tunavailable", "    dure enter agent-twin",
      "No Agent was selected.",
    ]);
    expect(requests).toEqual([]);
  });

  it("reports a name Agents in several projects share as JSON that says nothing was sent", async () => {
    const { run, requests } = await fixture({ otherAgents: [namesake] });
    const result = await run(["worker", "--json", "hello"]);
    expect(result.code).toBe(1);
    expect(failedReport(result, "not_sent").code).toBe("dure_send_target_ambiguous");
    expect(requests).toEqual([]);
  });

  it("sends a name Agents in several projects share to the sending Agent's own project", async () => {
    const { run, enter, requests } = await fixture({ otherAgents: [namesake, lead],
      environment: { HMUX_SESSION_ID: "session-lead", HMUX_WORKSPACE_ID: "workspace-lead" } });
    const result = await run(["worker", "hello"]);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("fixture/worker · written to PTY + Enter");
    expect(requests.map((request) => request.payload.target.sessionId)).toEqual(["session-1"]);
    expect(requests[0].payload.text).toBe("[dure send · from lead] hello");
    const submitted = await enter(["worker"]);
    expect(submitted).toMatchObject({ code: 0, stderr: "" });
    expect(requests.map((request) => request.payload.target.sessionId)).toEqual(["session-1", "session-1"]);
  });

  // An inbox message names its sender by Agent ID; a reply can address it as is (#1219).
  it("sends to an Agent by its exact Agent ID", async () => {
    const { run, requests } = await fixture({ otherAgents: [namesake] });
    const result = await run(["agent-1", "hello"]);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("fixture/worker · written to PTY + Enter");
    expect(requests.map((request) => request.payload.target.sessionId)).toEqual(["session-1"]);
  });

  it("sends to the Agent a pane shows by the pane's ID, though its name is shared (#1211)", async () => {
    // The app's saved projection lists the pane whether or not a window mounts it.
    const clientPresentation = savedClientPresentation([
      savedPane("pane-worker", { agentId: "agent-1" }), savedPane("pane-namesake", { agentId: "agent-stale" })]);
    const { run, requests } = await fixture({ otherAgents: [namesake], clientPresentation });
    const result = await run(["pane-worker", "hello"]);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("fixture/worker · written to PTY + Enter");
    expect(requests.map((request) => request.payload.target.sessionId)).toEqual(["session-1"]);
  });

  it("does not turn a refused delivery into success or retry it", async () => {
    const { run, requests } = await fixture({ refused: true });
    const result = await run(["worker", "--stdin", "--json"], "hello");
    expect(result.code).not.toBe(0);
    expect(failedReport(result, "outcome_unknown").code).toBe("stale_generation");
    expect(result.stderr).toContain("stale_generation");
    expect(requests).toHaveLength(1);
  });
});

describe("dure enter", () => {
  const TARGET = { schemaVersion: 1, targetPanelId: "agent:agent-1", hostId: "local",
    sessionId: "session-1", workspaceId: "workspace-1" };

  it("writes its Enter through the Host draft guard by default", async () => {
    const { enter, requests } = await fixture();
    const result = await enter(["worker", "--idempotency-key", "enter-1"]);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("Sent Enter to fixture/worker");
    expect(requests).toEqual([{ path: "/hmux/input", authorization: "Bearer fixture-token", payload: {
      target: TARGET, text: "", enter: true, idempotencyKey: "enter-1", draftGuardWaitMs: 30_000,
    } }]);
  });

  it.each([
    [["--draft-wait", "4"], 4_000],
    [["--draft-wait", "0"], 0],
  ])("takes the dure send draft options %j", async (options, waitMs) => {
    const { enter, requests } = await fixture();
    const result = await enter(["worker", ...options]);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(requests).toHaveLength(1);
    expect(requests[0].payload.draftGuardWaitMs).toBe(waitMs);
  });

  it.each([[["--ignore-draft"]], [["--draft-wait", "4", "--ignore-draft"]]])(
    "sends --ignore-draft's Enter through the app as ordinary input with a warning: %j", async (options) => {
      const { enter, requests } = await fixture();
      const result = await enter(["worker", ...options]);
      expect(result.code).toBe(0);
      expect(requests).toHaveLength(1);
      expect(requests[0].payload).not.toHaveProperty("draftGuardWaitMs");
      expect(result.stderr).toContain("dure enter: warning: worker was sent as ordinary input");
    });

  it.each([
    [["--draft-wait", "61"], "--draft-wait requires whole seconds from 0 to 60"],
  ])("rejects %j before delivery", async (options, message) => {
    const { enter, requests } = await fixture();
    const result = await enter(["worker", ...options]);
    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain(message);
    expect(requests).toEqual([]);
  });

  it("reports a refusal as not written, without offering a tracked message", async () => {
    const { enter, requests } = await fixture({ refused: true, refusal: {
      code: "hmux_input_draft_pending",
      message: "the target terminal is reserved for its user; nothing was written",
      deliveryState: "not_written",
    } });
    const result = await enter(["worker", "--draft-wait", "2"]);
    expect(result.code).not.toBe(0);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("hmux_input_draft_pending");
    expect(result.stderr).toContain("after waiting 2s");
    expect(result.stderr).toContain("or another dialog, that only they should answer");
    // No program reports a list the user's Enter opened, so the refusal says what may be there and what ends it.
    expect(result.stderr).toContain("or they pressed Enter, and what that opened (such as a /model list) may still be on screen");
    expect(result.stderr).toContain("what their Enter opened clears once the agent starts new work or Dure sees its prompt again");
    expect(result.stderr).toContain("--ignore-draft writes over the user's draft; a current local session still holds it for a prompt, a dialog or what their Enter opened, but through the Dure app");
    // A caller's own --no-enter text never clears by waiting; the override is its way out.
    expect(result.stderr).toContain("or to submit text you sent with dure send --no-enter");
    expect(result.stderr).toContain("so no wait clears it");
    expect(result.stderr).not.toContain("--track");
    expect(requests).toHaveLength(1);
  });

  it("warns when an app that predates the guard sends an ordinary Enter", async () => {
    const { enter, requests } = await fixture({ appCapabilities: [] });
    const result = await enter(["worker"]);
    expect(result.code).toBe(0);
    expect(requests[0].payload).not.toHaveProperty("draftGuardWaitMs");
    expect(result.stderr).toContain("dure enter: warning: worker was sent without waiting");
    expect(result.stderr).toContain("Restart the updated Dure app");
  });

  it("warns when the session's Host answers the guarded Enter with ordinary input", async () => {
    const { enter } = await fixture({ unguardedHost: true });
    const result = await enter(["worker"]);
    expect(result.code).toBe(0);
    expect(result.stderr).toContain("dure enter: warning: worker was sent without waiting");
    expect(result.stderr).toContain("Restart that session");
  });

  it.each([[["--help"]], [["-h"]], [["worker", "--help"]], [["worker", "--draft-wait", "-h"]]])("prints its own help for %j", async (args) => {
    const { enter, requests } = await fixture();
    const result = await enter(args);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("Usage: dure enter <name> [options]");
    expect(result.stdout).toContain("Text sent with dure send --no-enter is such");
    expect(requests).toEqual([]);
  });
});
