import { describe, expect, it } from "vitest";
import {
  agentRuntimeTransitionBody,
  parseAgentRuntimeAtRest,
  parseAgentRuntimeWaitingEnvelope,
} from "../cli/lib/contracts/agent-runtime.mjs";

const waiting = {
  changeId: "at-rest-change-1",
  askedRevision: 7,
  choice: { account: { id: "work" }, model: { id: null }, interactionProfile: "structured_protocol" },
  askedAtMs: 1_000,
  deadlineMs: 2_000,
};

describe("the change an agent keeps for its rest, as its backend shows it (#3902)", () => {
  it("reads what was chosen, and a null id as the provider's default", () => {
    expect(parseAgentRuntimeAtRest({ ...waiting, later: true })).toEqual(waiting);
  });

  it("reads the cause of one that ended without applying", () => {
    expect(parseAgentRuntimeAtRest({ ...waiting, cause: "deadline_passed" })?.cause).toBe("deadline_passed");
  });

  it("reads a move to another provider only where it stands alone (#2857)", () => {
    const moveTo = { providerId: "codex", account: { id: "codex-work" } };
    const move = { ...waiting, choice: { moveTo } };
    expect(parseAgentRuntimeAtRest(move)).toEqual(move);
    for (const choice of [
      { ...waiting.choice, moveTo },
      { moveTo: { providerId: "codex" } },
      { moveTo: { account: { id: null } } },
      { moveTo: true },
    ]) expect(parseAgentRuntimeAtRest({ ...waiting, choice })).toBeUndefined();
  });

  it("reads the stop its agent goes on from, and passes over one it can't read (#4621)", () => {
    const goesOnFrom = "epoch-1:stop-1";
    expect(parseAgentRuntimeAtRest({ ...waiting, goesOnFrom })?.goesOnFrom).toBe(goesOnFrom);
    expect(parseAgentRuntimeAtRest({ ...waiting, goesOnFrom: true })).toEqual(waiting);
  });

  it.each([
    ["no change", undefined],
    ["no choice", { ...waiting, choice: undefined }],
    ["a choice that changes nothing", { ...waiting, choice: {} }],
    ["a pick without an id", { ...waiting, choice: { model: {} } }],
    ["a pick that is no record", { ...waiting, choice: { effort: "high" } }],
    ["a profile it does not know", { ...waiting, choice: { interactionProfile: "voice" } }],
    ["no change ID", { ...waiting, changeId: "" }],
    ["a revision before the first", { ...waiting, askedRevision: 0 }],
    ["no deadline", { ...waiting, deadlineMs: undefined }],
    ["an empty cause", { ...waiting, cause: "" }],
  ])("shows no change for %s", (_, value) => {
    expect(parseAgentRuntimeAtRest(value)).toBeUndefined();
  });
});

describe("the answer to a request whose change waits (#3902)", () => {
  it("names the change and the busy reason", () => {
    expect(parseAgentRuntimeWaitingEnvelope({
      schemaVersion: 1, atRest: waiting, reasonCode: "agent_turn_running",
    })).toEqual({ atRest: waiting, reasonCode: "agent_turn_running" });
  });

  it.each([
    ["a receipt", { schemaVersion: 1, receipt: {}, atRest: waiting, reasonCode: "agent_turn_running" }],
    ["no reason", { schemaVersion: 1, atRest: waiting }],
    ["a change it can't read", { schemaVersion: 1, atRest: { ...waiting, choice: {} }, reasonCode: "agent_turn_running" }],
    ["another schema", { schemaVersion: 2, atRest: waiting, reasonCode: "agent_turn_running" }],
  ])("is not read from %s", (_, value) => {
    expect(parseAgentRuntimeWaitingEnvelope(value)).toBeUndefined();
  });
});

describe("a request that asks to wait (#3902)", () => {
  const request = { agentId: "agent-1", targetInteractionProfile: "native_cli", expectedSourceRevision: 7 };

  it("carries no field unless asked, so a request in flight keeps its identity", () => {
    expect(agentRuntimeTransitionBody(request)).not.toHaveProperty("atRest");
  });

  it("names the waiting change it was built on and how long it may wait", () => {
    expect(agentRuntimeTransitionBody({ ...request, atRest: {} }).atRest).toEqual({});
    expect(agentRuntimeTransitionBody({
      ...request, atRest: { replaces: "at-rest-change-1", withinMs: 60_000 },
    }).atRest).toEqual({ replaces: "at-rest-change-1", withinMs: 60_000 });
    expect(agentRuntimeTransitionBody({ ...request, atRest: { goesOn: true } }).atRest).toEqual({ goesOn: true });
  });
});
