import { describe, expect, it } from "vitest";
import {
  ambiguousAgentsMessage,
  matchingAgents,
  qualifiedAgentName,
} from "../cli/lib/client-registry.mjs";

const agent = (id, name, project, sessionId = `session-${id}`) => ({ id, name, project, sessionId });

// A live Agent in the caller's project shares its name with an old record in
// another project, and the caller runs in its own Session (#1112).
const live = agent("agent-live", "reviewer", "alpha");
const stale = agent("agent-stale", "reviewer", "beta", "agent-stale");
const caller = agent("agent-lead", "lead", "alpha", "session-lead");
const registry = { agents: [live, stale, caller] };

describe("name selection scoped to the caller's project", () => {
  it("selects the caller's own project's Agent for a name several projects share", () => {
    expect(matchingAgents(registry, "reviewer", { callerSessionId: "session-lead" })).toEqual([live]);
  });

  it("keeps every match without a caller, or when the caller is not one registered Agent", () => {
    expect(matchingAgents(registry, "reviewer")).toEqual([live, stale]);
    expect(matchingAgents(registry, "reviewer", { callerSessionId: "session-unknown" })).toEqual([live, stale]);
    const twice = { agents: [...registry.agents, { ...caller, id: "agent-lead-2" }] };
    expect(matchingAgents(twice, "reviewer", { callerSessionId: "session-lead" })).toEqual([live, stale]);
  });

  it("keeps every match when the caller's project has none or several of them", () => {
    const elsewhere = { agents: [live, stale, agent("agent-lead", "lead", "gamma", "session-lead")] };
    expect(matchingAgents(elsewhere, "reviewer", { callerSessionId: "session-lead" })).toEqual([live, stale]);
    const second = agent("agent-live-2", "reviewer", "alpha");
    const several = { agents: [live, second, stale, caller] };
    expect(matchingAgents(several, "reviewer", { callerSessionId: "session-lead" })).toEqual([live, second, stale]);
  });

  it("never treats two Agents without a project as the caller's project", () => {
    const loose = { agents: [agent("agent-1", "reviewer"), agent("agent-2", "reviewer"), agent("agent-lead", "lead", undefined, "session-lead")] };
    expect(matchingAgents(loose, "reviewer", { callerSessionId: "session-lead" })).toHaveLength(2);
  });

  it("leaves a unique match and an exact Agent ID unchanged", () => {
    expect(matchingAgents(registry, "beta/reviewer", { callerSessionId: "session-lead" })).toEqual([stale]);
    expect(matchingAgents(registry, "agent-stale", { callerSessionId: "session-lead" })).toEqual([stale]);
  });
});

// An inbox message names its sender by Agent ID; a reply can use it as is (#1219).
describe("Agent ID selection", () => {
  it("selects the Agent with that exact ID", () => {
    expect(matchingAgents(registry, "agent-live")).toEqual([live]);
    expect(matchingAgents(registry, "agent-unknown")).toEqual([]);
  });

  it("puts an exact Agent ID before a name or Session ID that happens to equal it", () => {
    const namesake = agent("agent-2", "agent-live", "beta", "agent-live");
    expect(matchingAgents({ agents: [live, namesake] }, "agent-live")).toEqual([live]);
  });
});

describe("ambiguous name refusal", () => {
  it("lists the candidates first and ends with the refusal", () => {
    const lines = ambiguousAgentsMessage("reviewer", [live, stale]).split("\n");
    expect(lines).toEqual([
      "'reviewer' matches multiple Agents:",
      "  alpha/reviewer (session-agent-live)",
      "  beta/reviewer (agent-stale)",
      "No Agent was selected. Name one as project/name or by its Session ID.",
    ]);
  });

  it("qualifies an Agent by project and display name", () => {
    expect(qualifiedAgentName({ ...live, displayName: "Code reviewer" })).toBe("alpha/Code reviewer");
    expect(qualifiedAgentName({ name: "session-1" })).toBe("session-1");
  });
});
