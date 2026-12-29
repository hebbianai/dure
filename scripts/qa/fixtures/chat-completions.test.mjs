import { expect, test, vi } from "vitest";
import { checkProgramTurns } from "./chat-completions.mjs";

test.each([
  ["goose", ["run", "--interactive", "--text=", "--with-builtin", "developer"]],
  ["hermes", ["chat", "--tui"]],
])("%s status checks use a direct session and wait for identification before input", async (providerId, args) => {
  const binary = "/fixture/bin/" + providerId;
  const evidence = { providerId, modelRequests: [] };
  const model = {};
  const startup = [
    { agentIdentity: { agent: providerId }, agentRuntimeState: null },
    { agentIdentity: { agent: providerId }, agentRuntimeState: { lifecycle: "starting" } },
    { agentIdentity: { agent: null }, agentRuntimeState: { lifecycle: "running" } },
  ];
  let identified = false;
  let turns = 0;
  const stop = vi.fn();
  const start = vi.fn(async () => ({
    async show() {
      if (startup.length) return startup.shift();
      identified = true;
      const rest = !turns && providerId === "hermes" ? "idle" : "done";
      return {
        agentIdentity: { agent: providerId },
        agentRuntimeState: {
          lifecycle: "running", activity: model.release ? "working" : "waiting",
          program_status: { state: model.release ? "working" : rest },
          turn_completed_count: turns ? String(turns) : undefined,
        },
      };
    },
    async send(text) {
      expect(identified).toBe(true);
      if (text === "DURE_QUIET") model.quietStarted = performance.now() - 35_000;
      evidence.modelRequests.push(text);
      model.release = () => { turns++; };
    },
    editor: () => true,
    idleEditor: () => true,
    stop,
  }));
  let elapsed = 0;
  const clock = vi.spyOn(performance, "now").mockImplementation(() => elapsed);
  const waitFor = async (observe, label) => {
    if (providerId === "hermes" && label.endsWith(" settled")) elapsed += 2500;
    for (let attempt = 0; attempt < 4; attempt++) {
      const value = await observe();
      if (value) return value;
    }
    throw new Error(label);
  };
  try {
    await checkProgramTurns({
      start, binary, args, waitFor, model, evidence,
      async advanceModel() {
        model.release();
        model.release = undefined;
      },
    });
  } finally {
    clock.mockRestore();
  }
  expect(start).toHaveBeenCalledExactlyOnceWith("status", [binary, ...args]);
  expect(evidence.modelRequests).toEqual(["DURE_FIRST", "DURE_QUIET"]);
  expect(turns).toBe(2);
  if (providerId === "hermes") expect(evidence.firstSettleMs).toBe(2500);
  expect(stop).toHaveBeenCalledOnce();
});

test("an unidentified direct session is stopped without sending a prompt", async () => {
  const send = vi.fn();
  const stop = vi.fn();
  await expect(checkProgramTurns({
    binary: "/fixture/bin/hermes", args: ["chat", "--tui"], evidence: { providerId: "hermes" },
    start: async () => ({
      editor: () => true,
      show: async () => ({ agentIdentity: { agent: "hermes" }, agentRuntimeState: null }),
      send, stop,
    }),
    async waitFor(observe, label) {
      if (!await observe()) throw new Error(label);
    },
  })).rejects.toThrow("running hermes agent before first input");
  expect(send).not.toHaveBeenCalled();
  expect(stop).toHaveBeenCalledOnce();
});

test("the direct smoke rejects a completion credited to an empty launch", async () => {
  const send = vi.fn();
  const stop = vi.fn();
  await expect(checkProgramTurns({
    binary: "/fixture/bin/goose", args: ["run", "--interactive", "--text="],
    evidence: { providerId: "goose", modelRequests: [] },
    start: async () => ({
      editor: () => true,
      show: async () => ({
        agentIdentity: { agent: "goose" },
        agentRuntimeState: {
          lifecycle: "running", activity: "waiting",
          program_status: { state: "done" }, turn_completed_count: "1",
        },
      }),
      send, stop,
    }),
    waitFor: (observe) => observe(),
  })).rejects.toThrow("empty launch");
  expect(send).not.toHaveBeenCalled();
  expect(stop).toHaveBeenCalledOnce();
});

test.each(["cline", "continue", "command-code"])("%s needs no OSC record to prove the quiet turn", async (providerId) => {
  const model = {};
  const evidence = { providerId, modelRequests: [] };
  let turns = 0;
  let working = false;
  const stop = vi.fn();
  const clock = vi.spyOn(performance, "now").mockReturnValue(50_000);
  try {
    await checkProgramTurns({
      drawn: true, binary: providerId, args: [], model, evidence,
      start: async () => ({
        editor: () => true, idleEditor: () => true, stop,
        show: async () => ({
          agentIdentity: { agent: providerId },
          agentRuntimeState: {
            lifecycle: "running", activity: working ? "working" : "waiting",
            source: "controller_input", turn_completed_count: String(turns),
          },
        }),
        async send(text) {
          evidence.modelRequests.push(text);
          working = true;
          if (text === "DURE_QUIET") model.quietStarted = 5000;
          model.release = () => { working = false; turns++; };
        },
      }),
      async advanceModel() {
        model.release();
        model.release = undefined;
      },
      async waitFor(observe, label) {
        const observed = await observe();
        if (!observed) throw new Error(label);
        return observed;
      },
    });
  } finally {
    clock.mockRestore();
  }
  expect(evidence.quietMs).toBe(45_000);
  expect(turns).toBe(2);
  expect(stop).toHaveBeenCalledOnce();
});
