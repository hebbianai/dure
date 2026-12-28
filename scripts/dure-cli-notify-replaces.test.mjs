import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport-error.mjs";
import { runNotifyCommand } from "../cli/lib/notify-command.mjs";

const cleanups = [];
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()();
});

const AGENT = { DURE_AGENT_ID: "agent-1" };
const REPLACES = "messages.replace.v1";

function planFile() {
  const root = mkdtempSync(join(tmpdir(), "dure-notify-replaces-"));
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  const plan = join(root, "plan.png");
  writeFileSync(plan, "the plan");
  return plan;
}

const quiet = { status: "not_sent", reason: "replaces" };
const receipt = (extra) => ({
  schemaVersion: 1, status: "kept", notice: "cnv-1:7", agent: { id: "agent-1", name: "Builder" },
  desktop: quiet, phone: quiet, kept: { conversation: "cnv-1", seq: 7, organizationId: "org-1" }, ...extra,
});

/** `dure notify` against a backend that lists `features` and answers the
 *  message with `notice`. */
function notify({ features = [REPLACES], notice = receipt(), status } = {}) {
  const requests = [];
  const output = { stdout: "", stderr: "" };
  const answers = {
    "team.status": status ?? (() => ({ schemaVersion: 1, personal: { features } })),
    "team.personal_upload": ({ do: step }) =>
      step === "end" ? { reply: { reply: "uploaded", attachment: "file-1" } } : { upload: "upload-1" },
    "phone_hub.notify": () => notice,
  };
  const run = (args, environment = AGENT) => runNotifyCommand(args, {
    loadDescriptor: () => null,
    loadBackend: async () => ({
      profile: { id: "local", expected: { capabilities: ["phone_hub.v1", "team.v1"] } }, transportOptions: {},
    }),
    environment,
    stdout: (text) => { output.stdout += text; },
    stderr: (text) => { output.stderr += text; },
    requestBackend: async (_profile, request) => {
      requests.push(request);
      return { result: answers[request.operation](request.body) };
    },
    pause: async () => undefined,
  });
  return { run, output, requests, operations: () => requests.map((request) => request.operation) };
}

describe("dure notify --replaces", () => {
  it("names the message the file replaces, and the receipt says which one it was", async () => {
    const kept = { ...receipt().kept, replaced: 5 };
    const sent = notify({ notice: receipt({ kept }) });
    expect(await sent.run(["--replaces", "3", "--file", planFile(), "--", "The legend moved"])).toBe(0);
    expect(sent.operations()[0]).toBe("team.status");
    expect(sent.requests.at(-1).body).toEqual({
      schemaVersion: 1, text: "The legend moved", sender: { agentId: "agent-1" }, attachments: ["file-1"], replaces: 3,
    });
    expect(sent.output.stdout).toBe("Kept for the person from Builder, with no notification: "
      + "desktop not shown and phone not alerted (it replaces a message the person has not written after)."
      + " The person reads it in your conversation: don't send it again.\n"
      + "This is message 7; it replaces message 5, which is folded under it.\n");
  });

  it("sends nothing to a backend that does not list it", async () => {
    const older = notify({ features: [] });
    expect(await older.run(["--replaces", "3", "--file", planFile(), "--", "The legend moved"])).toBe(1);
    expect(older.operations()).toEqual(["team.status"]);
    expect(older.output.stderr).toContain("does not take --replaces yet, so nothing was sent");

    const silent = notify({ status: () => { throw new BackendTransportError("backend_transport_timeout"); } });
    expect(await silent.run(["--replaces", "3", "--file", planFile(), "--", "The legend moved"])).toBe(1);
    expect(silent.operations()).toEqual(["team.status"]);
    expect(silent.output.stderr).toContain("backend_transport_timeout");
  });

  it.each([
    [["--replaces", "3"], "--replaces goes with --file"],
    [["--replaces", "0", "--file", "x"], "takes the number of the message"],
    [["--replaces", "3", "--file", "x", "--option", "A", "--option", "B"], "cannot be combined with --option"],
    [["--replaces", "3", "--file", "x", "--progress"], "cannot be combined with --progress"],
    [["--withdraw", "3", "--replaces", "3"], "takes nothing else"],
  ])("refuses %j before it asks the backend", async (options, says) => {
    const refused = notify();
    const words = options[0] === "--withdraw" ? [] : ["--", "The legend moved"];
    expect(await refused.run([...options, ...words])).toBe(2);
    expect(refused.output.stderr).toContain(says);
    expect(refused.requests).toEqual([]);
  });

  it.each([
    [{ refused: "invalid_replacement", why: "not_own" }, "Not sent: that message is not one of your own."],
    [{ refused: "invalid_replacement", why: "a_response" }, "Not sent: that message is your final response"],
    [{ refused: "invalid_replacement", why: "newer_rule" }, "Not sent: Dure did not take it as a newer version (newer_rule)."],
    [{ refused: "unknown_message" }, "Not sent: there is no message 3 in your conversation with the person."],
  ])("says why %j was not replaced", async (refusal, says) => {
    const notKept = { status: "not_sent", reason: "not_kept" };
    const refused = notify({ notice: receipt({
      status: "not_delivered", kept: null, notKept: "refused", refusal, desktop: notKept, phone: notKept }) });
    expect(await refused.run(["--replaces", "3", "--file", planFile(), "--", "The legend moved"])).toBe(1);
    expect(refused.output.stdout).toContain(says);
  });
});

describe("dure notify --file", () => {
  it("gives the message's number, and the command for next time when the name was sent before", async () => {
    const plan = planFile();
    const first = notify();
    expect(await first.run(["--file", plan, "--", "The plan"])).toBe(0);
    expect(first.operations()).not.toContain("team.status");
    expect(first.output.stdout).toContain("\nThis is message 7.\n");
    expect(first.output.stdout).not.toContain("--replaces");

    const again = notify({ notice: receipt({ kept: { ...receipt().kept, sameName: { seq: 4, name: "plan.png" } } }) });
    expect(await again.run(["--file", plan, "--", "The plan"])).toBe(0);
    expect(again.output.stdout).toContain("You sent plan.png before, in message 4.");
    expect(again.output.stdout).toContain(`dure notify --replaces 7 --file ${plan} -- "what changed"\n`);
  });
});
