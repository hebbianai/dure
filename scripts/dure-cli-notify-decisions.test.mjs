import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { runNotifyCommand } from "../cli/lib/notify-command.mjs";
import { sendAnywayCommand } from "../cli/lib/notify-decisions.mjs";

const agent = { DURE_AGENT_ID: "agent-1" };
const builder = { id: "agent-1", name: "Builder", project: "site" };
const asked = { schemaVersion: 1, status: "delivered", alerted: true, notice: "cnv-1:9",
  kept: { organizationId: "org-1", conversation: "cnv-1", seq: 9 }, agent: builder,
  desktop: { status: "shown" }, phone: { status: "queued" } };
const DECIDED_AT = Date.UTC(2026, 11, 20, 12);
const day = new Date(DECIDED_AT).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
const held = (since, decisions) => ({ schemaVersion: 1, status: "held", agent: builder,
  held: { newest: decisions.at(-1).number, since, decisions } });
const decision = (number, question, answer) => ({ number, question, answer, decidedAtMs: DECIDED_AT });
const features = (...more) => ({ result: { schemaVersion: 1, personal: { on: true, features: ["files.v1", ...more] } } });
const OFFERS = features("conversations.decisions.v1");

/** `dure notify` against a backend that answers `team.status` with
 *  `status` and a notice with `notice`. */
function withBackend({ status = () => OFFERS, notice = () => ({ result: asked }),
  capabilities = ["phone_hub.v1", "team.v1"] } = {}) {
  const requests = [];
  const output = { stdout: "", stderr: "" };
  const run = (args, environment = agent) => runNotifyCommand(args, {
    loadDescriptor: () => null,
    loadBackend: async () => ({ profile: { id: "local", expected: { capabilities } }, transportOptions: {} }),
    environment,
    stdout: (text) => { output.stdout += text; },
    stderr: (text) => { output.stderr += text; },
    request: async () => { throw new Error("no app is asked"); },
    requestBackend: async (_profile, request) => {
      requests.push(request);
      return request.operation === "team.status" ? status() : notice(request);
    },
    pause: async () => {},
  });
  const sent = () => requests.find((request) => request.operation === "phone_hub.notify")?.body;
  const statusAsked = () => requests.some((request) => request.operation === "team.status");
  return { run, output, sent, statusAsked };
}

const QUESTION = ["--option", "Keep the old tokens", "--option", "Start fresh", "The saved login can't be read. Which?"];

describe("dure notify reads what the person decided before it asks (#2846)", () => {
  it("says which decisions the agent read, only to a backend that keeps them", async () => {
    const first = withBackend();
    expect(await first.run(QUESTION)).toBe(0);
    expect(first.sent()).toMatchObject({ decisionsRead: 0, ask: { response: { kind: "select" } } });
    const read = withBackend();
    expect(await read.run(["--decisions-read", "7", ...QUESTION])).toBe(0);
    expect(read.sent().decisionsRead).toBe(7);

    // A backend from before, or one that can't say, gets the question as
    // before: nothing in this ever holds one back.
    for (const backend of [
      withBackend({ status: () => features() }),
      withBackend({ status: () => { throw new Error("unreachable"); } }),
      withBackend({ capabilities: ["phone_hub.v1"] }),
    ]) {
      expect(await backend.run(["--decisions-read", "7", ...QUESTION])).toBe(0);
      expect(backend.sent()).not.toHaveProperty("decisionsRead");
      expect(backend.sent().ask.response.kind).toBe("select");
    }
  });

  it("never holds a plain message or a question that asks leave", async () => {
    const plain = withBackend();
    expect(await plain.run(["The build is green."])).toBe(0);
    expect(plain.statusAsked()).toBe(false);
    expect(plain.sent()).not.toHaveProperty("decisionsRead");

    const leave = withBackend();
    expect(await leave.run(["--permission", ...QUESTION])).toBe(0);
    expect(leave.statusAsked()).toBe(false);
    expect(leave.sent()).not.toHaveProperty("decisionsRead");
    expect(leave.sent().ask).toMatchObject({ permission: true, response: { kind: "select" } });

    // Leave asked in words is a message, as without the flag.
    const words = withBackend();
    expect(await words.run(["--permission", "Publish the 0.3.0 notes to the stores now?"])).toBe(0);
    expect(words.statusAsked()).toBe(false);
    expect(words.sent()).not.toHaveProperty("ask");
  });

  it("never holds a question with files, which reached the backend before it", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-notify-decisions-"));
    try {
      const plan = join(root, "plan.png");
      writeFileSync(plan, "the plan");
      const backend = withBackend({ notice: (request) => {
        if (request.operation !== "team.personal_upload") return { result: asked };
        const step = request.body.do;
        if (step === "begin") return { result: { schemaVersion: 1, upload: "upload-1" } };
        if (step === "part") return { result: { schemaVersion: 1, received: request.body.offset } };
        return { result: { schemaVersion: 1, reply: { reply: "uploaded", attachment: "file-1" } } };
      } });
      expect(await backend.run(["--file", plan, ...QUESTION])).toBe(0);
      expect(backend.statusAsked()).toBe(false);
      expect(backend.sent()).not.toHaveProperty("decisionsRead");
      expect(backend.sent()).toMatchObject({ attachments: ["file-1"], ask: { response: { kind: "select" } } });
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("holds the question, says what to do first and gives the command that sends it anyway", async () => {
    const backend = withBackend({ notice: () => ({ result: held(0, [
      decision(3, "The saved login can't be read. Keep the old tokens or start fresh?", "Start fresh"),
      decision(7, "Store notes: English only, or every locale?", "Every locale."),
    ]) }) });
    expect(await backend.run(QUESTION)).toBe(3);
    const lines = backend.output.stdout.split("\n");
    expect(lines[0]).toMatch(/^Read what the person decided for site before you ask: your question was not sent\./u);
    expect(lines[0]).toContain(`("As you decided on ${day}: Every locale.")`);
    expect(lines[0]).not.toContain("locale..");
    expect(lines[0]).toContain("A decision is never a permission");
    expect(lines[2]).toBe("  dure notify --decisions-read 7 --option 'Keep the old tokens' --option 'Start fresh' "
      + "'The saved login can'\\''t be read. Which?'");
    expect(lines.slice(4)).toEqual([
      "Decided for site:",
      `3. ${day}: The saved login can't be read. Keep the old tokens or start fresh?`,
      "   Start fresh",
      `7. ${day}: Store notes: English only, or every locale?`,
      "   Every locale.",
      "",
    ]);
  });

  it("after a first read, lists only what was decided since", async () => {
    const backend = withBackend({ notice: () => ({ result: held(7, [decision(9, "Squash or merge?", "Squash")]) }) });
    expect(await backend.run(["--decisions-read", "7", "--json", ...QUESTION])).toBe(3);
    const receipt = JSON.parse(backend.output.stdout);
    expect(receipt).toMatchObject({ ok: false, status: "held", held: { newest: 9, since: 7 } });
    expect(receipt.command).toBe("dure notify --decisions-read 9 --json --option 'Keep the old tokens' "
      + "--option 'Start fresh' 'The saved login can'\\''t be read. Which?'");

    const words = withBackend({ notice: () => ({ result: held(7, [decision(9, "Squash or merge?", "Squash")]) }) });
    expect(await words.run(["--decisions-read", "7", ...QUESTION])).toBe(3);
    expect(words.output.stdout).toContain("\nDecided for site after decision 7:\n9. ");
  });

  it("refuses a number it can't read, and one without a question", async () => {
    for (const [args, says] of [
      [["--decisions-read", "seven", ...QUESTION], "--decisions-read takes the number a held question printed."],
      [["--decisions-read", "7", "The build is green."], "--decisions-read goes with a question"],
    ]) {
      const backend = withBackend();
      expect(await backend.run(args)).toBe(2);
      expect(backend.output.stderr).toContain(says);
      expect(backend.sent()).toBeUndefined();
    }
  });
});

describe("the command that sends a held question anyway", () => {
  it("says the newest decision read in front, once, and keeps the rest as given", () => {
    expect(sendAnywayCommand(["--decisions-read=2", "--field", "Day=Monday", "--", "-1 or 2?"], 5))
      .toBe("dure notify --decisions-read 5 --field 'Day=Monday' -- '-1 or 2?'");
    expect(sendAnywayCommand(["--decisions-read", "2", "--option", "a b", "--option", "c", "Which?"], 3))
      .toBe("dure notify --decisions-read 3 --option 'a b' --option c 'Which?'");
    expect(sendAnywayCommand(["--option", "it's", "--option", "no", "Which?"], 1))
      .toBe("dure notify --decisions-read 1 --option 'it'\\''s' --option no 'Which?'");
  });
});
