import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { CommandExit } from "../cli/lib/process-exit.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import {
  NOT_SENT, OUTCOME_UNKNOWN, SendFailure, peerDeliveryState, reportSendFailure, sendFailureReport,
} from "../cli/lib/send-failure.mjs";

const homes = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const home of homes.splice(0)) fs.rmSync(home, { recursive: true, force: true });
});

/** A file of text to send with --file. */
function textFile(text) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-send-failure-"));
  homes.push(home);
  const file = path.join(home, "note.md");
  fs.writeFileSync(file, text);
  return file;
}

/** A backend's own refusal while it serves as many requests as it may: one
 * it expects the same request to get past. */
const busy = () => new BackendTransportError("backend_transport_remote_error", {
  details: { code: "backend_busy", disposition: "retry_same" } });

/** runSendCommand with no app list, on a backend whose selection gives
 * `backend`: what it printed on stdout and the sentences it failed with. */
async function send(args, { backend = { error: busy() }, ...collaborators } = {}) {
  const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
  vi.spyOn(process.stderr, "write").mockImplementation(() => true);
  const failures = [];
  const c = {
    parseOptions: parseOpts, loadRegistry: () => ({ agents: [] }), resolveAgent: (_registry, query) => query,
    send: vi.fn(), sendExactSession: vi.fn(), sendTracked: vi.fn(), sendDelivery: vi.fn(async () => null),
    targetBackend: async () => backend, fail: (message) => { failures.push(message); }, environment: {},
    ...collaborators,
  };
  await runSendCommand(args, c);
  return { ...c, failures, printed: stdout.mock.calls.map(([chunk]) => chunk).join("") };
}

const BUSY_SENTENCE = "The backend cannot be used (backend_busy): the backend rejected the request. Nothing was sent.";

describe("dure send --json when the send fails", () => {
  it("reports a backend that refused it as JSON: its own code, nothing sent, and that it may be retried", async () => {
    const c = await send(["research-lead", "--file", textFile("short note\n"), "--json"]);
    expect(JSON.parse(c.printed)).toEqual({ apiVersion: "dure.send/v1", ok: false, error: {
      code: "dure_send_backend_unavailable", message: BUSY_SENTENCE, deliveryState: NOT_SENT,
      cause: { code: "backend_transport_remote_error", message: "the backend rejected the request",
        remoteCode: "backend_busy", disposition: "retry_same" },
    } });
    expect(c.failures).toEqual([BUSY_SENTENCE]);
    expect(c.sendExactSession).not.toHaveBeenCalled();
  });

  it("names the backend's own refusal in the sentence, and prints no report, without --json", async () => {
    const c = await send(["research-lead", "--file", textFile("short note\n")]);
    expect(c.printed).toBe("");
    expect(c.failures).toEqual([BUSY_SENTENCE]);
  });

  it.each([
    [["worker"], "Input text must not be empty"],
    [["worker", "--track", "--no-enter", "hello"], "--track sends a message that is always submitted"],
    [["worker", "--stdin", "hello"], "Choose exactly one input source"],
  ])("reports %j, which it refuses before any target is read, as invalid arguments", async (args, words) => {
    const c = await send([args[0], "--json", ...args.slice(1)], { backend: null });
    const report = JSON.parse(c.printed);
    expect(report).toMatchObject({ apiVersion: "dure.send/v1", ok: false,
      error: { code: "dure_send_invalid_arguments", deliveryState: NOT_SENT } });
    expect(report.error.message).toContain(words);
    expect(c.failures).toEqual([report.error.message]);
  });

  it("reports a tracked message whose outcome is unknown so it is not sent again, with where to read it", async () => {
    const unknown = new SendFailure("message_submission_unknown", "Message submission outcome is unknown (backend_transport_timeout)",
      { deliveryState: OUTCOME_UNKNOWN, cause: new BackendTransportError("backend_transport_timeout"),
        receiptPath: "/private/message.1.json" });
    const agent = { id: "agent-1", name: "lead", project: "fixture", sessionId: "session-1" };
    const c = await send(["lead", "--track", "--json", "hello"], {
      loadRegistry: () => ({ agents: [agent] }), resolveAgent: () => agent,
      sendTracked: vi.fn(async () => { throw unknown; }), findSuccessor: vi.fn(async () => null),
    });
    expect(JSON.parse(c.printed).error).toEqual({ code: "message_submission_unknown", message: unknown.message,
      deliveryState: OUTCOME_UNKNOWN, cause: { code: "backend_transport_timeout",
        message: "the backend request exceeded its deadline" }, receiptPath: "/private/message.1.json" });
  });

  it("reports a failure no send path stated as one whose outcome is unknown", async () => {
    const agent = { id: "agent-1", name: "lead", project: "fixture", sessionId: "session-1" };
    const c = await send(["lead", "--track", "--json", "hello"], {
      loadRegistry: () => ({ agents: [agent] }), resolveAgent: () => agent,
      sendTracked: vi.fn(async () => { throw new TypeError("unexpected receipt shape"); }),
    });
    expect(JSON.parse(c.printed).error).toEqual({ code: "dure_send_failed", message: "unexpected receipt shape",
      deliveryState: OUTCOME_UNKNOWN });
    expect(c.failures).toEqual(["unexpected receipt shape"]);
  });

  it("reads --json as the option parser does, so a flag's value is not taken for it", async () => {
    const c = await send(["worker", "--window-label", "--json"], { backend: null });
    expect(c.printed).toBe("");
    expect(c.failures).toEqual(["Input text must not be empty"]);
  });
});

describe("a send failure's report", () => {
  it("counts only a peer's not_written as nothing sent", () => {
    expect(["not_written", "unknown", "partial", "body_written_submit_unknown", undefined].map(peerDeliveryState))
      .toEqual([NOT_SENT, OUTCOME_UNKNOWN, OUTCOME_UNKNOWN, OUTCOME_UNKNOWN, OUTCOME_UNKNOWN]);
  });

  it("reports a backend failure a backend command already reported, keeping only its code, sentence and refusal", () => {
    const reported = { code: "backend_transport_remote_error", message: "the backend rejected the request",
      remoteCode: "recovering", disposition: "terminal", details: { privatePath: "/Users/someone" }, status: 503 };
    const failure = new SendFailure("dure_send_target_unavailable", "x", { cause: reported });
    expect(sendFailureReport(failure).error).toEqual({ code: "dure_send_target_unavailable", message: "x",
      deliveryState: NOT_SENT, cause: { code: "backend_transport_remote_error",
        message: "the backend rejected the request", remoteCode: "recovering", disposition: "terminal" } });
  });

  it.each([
    ["an Error that is no backend request's", Object.assign(new Error("private detail"), { code: "backend_transport_timeout" })],
    ["an object without a valid code", { code: "not a token", message: "x" }],
    ["an object without a sentence", { code: "backend_transport_timeout" }],
  ])("names no cause for %s", (_case, cause) => {
    const failure = new SendFailure("dure_send_target_unavailable", "x", { cause });
    expect(sendFailureReport(failure).error).toEqual({ code: "dure_send_target_unavailable", message: "x",
      deliveryState: NOT_SENT });
  });

  it("names no cause that is not a backend request's own failure", () => {
    const failure = new SendFailure("dure_send_target_unavailable", "x", { cause: new Error("private detail") });
    expect(sendFailureReport(failure).error).toEqual({ code: "dure_send_target_unavailable", message: "x",
      deliveryState: NOT_SENT });
  });

  it("leaves a failure the CLI already printed to the entry point", () => {
    const exit = new CommandExit(1);
    const stdout = { write: vi.fn() };
    expect(() => reportSendFailure(exit, { json: true, fail: vi.fn(), stdout })).toThrow(exit);
    expect(stdout.write).not.toHaveBeenCalled();
  });
});
