import { afterEach, describe, expect, it, vi } from "vitest";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { PROVIDERS } from "../cli/lib/contracts/provider-catalog.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";

afterEach(() => vi.restoreAllMocks());

const agentOf = (provider, fields = {}) => ({ id: "agent-1", name: "worker", project: "fixture", provider, sessionId: "session-1",
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId: "session-1", workspaceId: "workspace-1" },
  ...fields });
const sessionOf = (provider, activity = "waiting") => ({ sessionId: "session-1", provider: { id: provider },
  runtime: { agentRuntimeState: { lifecycle: "running", activity } } });

/** Sends `args` to `target`, whose Session reads as `session`; what was
 * written, and the failure report --json printed, if any. */
async function send(target, args, session) {
  const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
  vi.spyOn(process.stderr, "write").mockImplementation(() => true);
  const written = [];
  const input = { sessionId: "session-1", workspaceId: "workspace-1", receipt: {} };
  const readSession = vi.fn(async () => session);
  await runSendCommand(["worker", "--json", ...args], {
    parseOptions: parseOpts, loadRegistry: () => ({ agents: [] }), resolveAgent: () => target,
    send: async (_registry, _agent, text) => { written.push(text); return input; },
    sendExactSession: async (_sessionId, text) => { written.push(text); return input; },
    targetBackend: async () => null, sendDelivery: async () => null, readSession, fail: () => {}, environment: {},
  });
  const report = JSON.parse(stdout.mock.calls.at(-1)[0]);
  return { written, error: report.error, reads: readSession.mock.calls.length };
}

const command = (name, length) => `/${name} `.padEnd(length, "x");

describe("a provider command its terminal would take as pasted text", () => {
  it.each([["claude", "Claude Code", "compact", 800], ["codex", "Codex", "review", 1000]])(
    "%s: runs at the limit, and is refused one character beyond it with nothing written", async (provider, label, name, limit) => {
      expect(PROVIDERS[provider].terminalCommand.maxCharacters).toBe(limit);
      for (const target of [agentOf(provider), "session-1"]) {
        const fits = command(name, limit);
        expect(await send(target, [fits], sessionOf(provider))).toMatchObject({ written: [fits], error: undefined });
        const refused = await send(target, [`${fits}x`], sessionOf(provider));
        expect(refused.written).toEqual([]);
        expect(refused.error).toMatchObject({ code: "dure_send_command_too_long", deliveryState: "not_sent" });
        expect(refused.error.message).toContain(`${label} would read this /${name} as pasted text, not run it`);
        expect(refused.error.message).toContain(`${limit + 1} characters`);
        expect(refused.error.message).toContain(`up to ${limit} characters`);
        expect(refused.error.message).toMatch(/Shorten it, or .* Nothing was sent\.$/);
      }
    });

  it("counts lines for Claude Code, which takes three, and not for Codex", async () => {
    const lines = (name, count) => `/${name} a${"\nb".repeat(count - 1)}`;
    for (const text of [lines("compact", 3), "/compact a\r\nb\r\nc"]) {
      expect((await send(agentOf("claude"), [text], sessionOf("claude"))).written).toEqual([text]);
    }
    for (const text of [lines("compact", 4), "/compact a\rb\rc\rd", `${lines("compact", 3)}\n`]) {
      const refused = await send(agentOf("claude"), [text], sessionOf("claude"));
      expect(refused.written).toEqual([]);
      expect(refused.error.code).toBe("dure_send_command_too_long");
      expect(refused.error.message).toContain("on 4 lines");
      expect(refused.error.message).toContain("on up to 3 lines");
    }
    const review = lines("review", 20);
    expect((await send(agentOf("codex"), [review], sessionOf("codex"))).written).toEqual([review]);
  });

  it("counts a tab as the four spaces Claude Code makes of it, and Korean text by the character", async () => {
    const korean = `/compact ${"가".repeat(791)}`;
    expect((await send(agentOf("claude"), [korean], sessionOf("claude"))).written).toEqual([korean]);
    const tabs = `${command("compact", 797)}\t`;
    expect((await send(agentOf("claude"), [tabs], sessionOf("claude"))).error.message).toContain("801 characters");
    const review = `${command("review", 999)}\t`;
    expect((await send(agentOf("codex"), [review], sessionOf("codex"))).written).toEqual([review]);
  });

  it.each([["--no-enter"], ["--idempotency-key", "key-1"], ["--window-label", "main"], ["--ignore-draft"]])(
    "is refused with %s too", async (...flag) => {
      for (const target of [agentOf("claude"), agentOf(undefined)]) {
        const refused = await send(target, [...flag, command("compact", 801)], sessionOf("claude"));
        expect(refused.written).toEqual([]);
        expect(refused.error.code).toBe("dure_send_command_too_long");
      }
    });

  it("is refused during a turn, for its length and not for the turn", async () => {
    for (const provider of ["claude", "codex"]) {
      const refused = await send(agentOf(provider), [command("review", 1001)], sessionOf(provider, "working"));
      expect(refused.written).toEqual([]);
      expect(refused.error.code).toBe("dure_send_command_too_long");
    }
  });

  it("goes by the app's provider when the Session cannot be read, and is refused when neither is known", async () => {
    const known = await send(agentOf("claude"), [command("compact", 801)], undefined);
    expect(known).toMatchObject({ written: [], error: { code: "dure_send_command_too_long" } });
    const unknown = await send("session-1", [command("compact", 801)], undefined);
    expect(unknown).toMatchObject({ written: [], error: { code: "dure_send_target_unavailable", deliveryState: "not_sent" } });
    expect(unknown.error.message).toContain("up to 800 characters");
    const fits = command("compact", 800);
    expect((await send("session-1", [fits], undefined)).written).toEqual([fits]);
  });

  it("leaves a provider whose limit was not measured, and a draft in a Chat, as they were", async () => {
    const long = command("compact", 5000);
    expect((await send(agentOf("gemini"), [long], sessionOf("gemini"))).written).toEqual([long]);
    const chat = agentOf("claude", { interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local",
      interactionSessionId: "interaction-1" } });
    expect(await send(chat, ["--no-enter", long], sessionOf("claude"))).toMatchObject({ written: [long], reads: 0 });
  });
});

describe("an agent started by hand in a shell", () => {
  const inShell = (agent, activity) => {
    const session = sessionOf("local-shell", activity);
    return { ...session, runtime: { ...session.runtime, agentIdentity: { agent } } };
  };

  it("goes by the agent the Host sees there, not by the shell", async () => {
    const long = await send("session-1", [command("compact", 801)], inShell("claude"));
    expect(long).toMatchObject({ written: [], error: { code: "dure_send_command_too_long" } });
    const text = await send("session-1", ["/compact keep the API notes"], inShell("codex"));
    expect(text).toMatchObject({ written: [], error: { code: "dure_send_target_unavailable" } });
    const turn = await send("session-1", ["/review"], inShell("codex", "working"));
    expect(turn.written).toEqual([]);
    expect(turn.error.message).toContain("codex may drop /review");
    expect((await send("session-1", ["/compact"], inShell("claude", "working"))).written).toEqual(["/compact"]);
  });

  it("sends to a shell without an agent as before", async () => {
    const long = command("compact", 5000);
    expect((await send("session-1", [long], inShell(null))).written).toEqual([long]);
  });
});

it("counts an emoji as one character for Codex and as two for Claude Code", async () => {
  const review = `/review ${"😀".repeat(992)}`;
  expect((await send(agentOf("codex"), [review], sessionOf("codex"))).written).toEqual([review]);
  expect((await send(agentOf("codex"), [`${review}x`], sessionOf("codex"))).error.message).toContain("1001 characters");
  expect((await send(agentOf("claude"), [`/compact ${"😀".repeat(396)}`], sessionOf("claude"))).error.message)
    .toContain("801 characters");
});

describe("text after a Codex command that takes none", () => {
  it("is refused on a Session named by its ID, also with --no-enter", async () => {
    const refused = await send("session-1", ["--no-enter", "/compact keep the API notes"], sessionOf("codex"));
    expect(refused).toMatchObject({ written: [], error: { code: "dure_send_target_unavailable" } });
    const claude = await send("session-1", ["--no-enter", "/compact keep the API notes"], sessionOf("claude"));
    expect(claude.written).toEqual(["/compact keep the API notes"]);
  });

  it.each(["compact", "diff", "init", "status"])("refuses /%s with text, which Codex reads as a message", async (name) => {
    const refused = await send(agentOf("codex"), [`/${name} keep the API notes`], sessionOf("codex"));
    expect(refused).toMatchObject({ written: [], error: { code: "dure_send_target_unavailable", deliveryState: "not_sent" } });
    expect(refused.error.message).toBe(`Codex takes no text after /${name} and would read the line as a message, not run it. ` +
      `Send /${name} alone. Nothing was sent.`);
    for (const text of [`/${name}`, `/${name}\n`]) {
      expect((await send(agentOf("codex"), [text], sessionOf("codex"))).written).toEqual([text]);
    }
  });
});

describe("an ordinary long message", () => {
  it.each(["claude", "codex"])("goes to %s as before, also with a line that begins with a slash", async (provider) => {
    const text = `${"Please read this. ".repeat(200)}\n/compact is what I ran\n/review\n${"More. ".repeat(100)}`;
    expect(await send(agentOf(provider), [text], sessionOf(provider, "working"))).toMatchObject({
      written: [`[dure send · unregistered] ${text}`], error: undefined, reads: 0,
    });
  });
});
