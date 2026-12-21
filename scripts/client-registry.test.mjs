import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  agentMayRunOn,
  agentSelector,
  loadSessionClientProjection,
  matchingAgents,
  qualifiedAgentName,
} from "../cli/lib/client-registry.mjs";
import { savedClientPresentation, savedPane } from "./lib/dure-session-test-fixture.mjs";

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

describe("a name whose conversation another Agent continues (#2385)", () => {
  // The app shows the conversation's name on the Agent that continues it. The
  // ended record keeps its registered name, which its worktree is named by.
  const conversationId = "conversation-1";
  const ended = { ...agent("agent-ended", "lead-auth", "alpha"), conversationId, displayName: "lead-auth (1)" };

  it.each([
    ["under a name of its own", { ...agent("agent-next", "claude-1", "alpha"), conversationId, displayName: "lead-auth" }],
    ["under the same --name", { ...agent("agent-next", "lead-auth", "alpha"), conversationId }],
  ])("selects the Agent the app shows by it, started %s", (_how, next) => {
    const continued = { agents: [ended, next, caller] };
    expect(matchingAgents(continued, "lead-auth")).toEqual([next]);
    expect(matchingAgents(continued, "alpha/lead-auth")).toEqual([next]);
    expect(matchingAgents(continued, "lead-auth (1)")).toEqual([ended]);
  });

  it.each(["API reviewer", "reviewer (2)"])("keeps an Agent a person renamed '%s' in its own project", (displayName) => {
    // The lead started it with --name reviewer, and another project has a
    // reviewer of its own. Nobody continues its conversation.
    const renamed = { ...agent("agent-renamed", "reviewer", "alpha"), conversationId, displayName };
    const elsewhere = { agents: [renamed, stale, caller] };
    expect(matchingAgents(elsewhere, "reviewer", { callerSessionId: "session-lead" })).toEqual([renamed]);
    expect(matchingAgents(elsewhere, "reviewer")).toEqual([renamed, stale]);
    expect(matchingAgents({ agents: [renamed, caller] }, "reviewer")).toEqual([renamed]);
  });

  it("selects the ended Agent again once the one that went on is gone", () => {
    expect(matchingAgents({ agents: [ended, caller] }, "lead-auth")).toEqual([ended]);
  });

  it("still selects by a registered name nobody is shown under", () => {
    const renamed = { ...agent("agent-named", "claude-1", "alpha"), displayName: "ai quant lead" };
    expect(matchingAgents({ agents: [renamed, caller] }, "claude-1")).toEqual([renamed]);
  });
});

describe("the name that selects one Agent again", () => {
  it("is the name alone, or project/name when another Agent shares it", () => {
    expect(agentSelector(registry, caller)).toBe("lead");
    expect(agentSelector(registry, live)).toBe("alpha/reviewer");
    expect(matchingAgents(registry, agentSelector(registry, live))).toEqual([live]);
  });

  it("is none when no name tells two Agents apart", () => {
    const twin = agent("agent-twin", "reviewer", "alpha");
    expect(agentSelector({ agents: [live, twin] }, live)).toBeUndefined();
  });
});

describe("the backend the app's Agent list places an Agent on", () => {
  const local = { profile: { id: "local", transport: { kind: "local" } } };
  const devbox = { profile: { id: "devbox", transport: { kind: "ssh" } } };
  it.each([
    ["a terminal Agent", { runtimeBinding: { source: "ssh", hostId: "host-Ab3xYz_1", backendProfileId: "devbox" } }, false, true],
    ["a terminal Agent an older app listed", { runtimeBinding: { source: "ssh", hostId: "devbox" } }, false, true],
    ["a Chat Agent", { interactionProfile: { kind: "structured_protocol", backendProfileId: "local" } }, true, false],
    ["an Agent it places nowhere", {}, true, true],
  ])("decides where %s can run", (_case, placed, onLocal, onDevbox) => {
    expect(agentMayRunOn({ ...live, ...placed }, local)).toBe(onLocal);
    expect(agentMayRunOn({ ...live, ...placed }, devbox)).toBe(onDevbox);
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

// The app's saved projection lists every Space's panes, mounted or not (#1211).
describe("pane ID selection", () => {
  const withPanes = {
    ...registry,
    clientPresentation: savedClientPresentation([
      savedPane("pane-stale", { agentId: "agent-stale" }),
      savedPane("pane-shell"),
      savedPane("pane-gone", { agentId: "agent-removed" }),
    ]),
  };

  it("selects the Agent a saved pane shows, even where its name is shared", () => {
    expect(matchingAgents(withPanes, "pane-stale", { callerSessionId: "session-lead" })).toEqual([stale]);
  });

  it("selects nothing for a pane without an Agent, an Agent no longer listed or an unknown pane", () => {
    expect(matchingAgents(withPanes, "pane-shell")).toEqual([]);
    expect(matchingAgents(withPanes, "pane-gone")).toEqual([]);
    expect(matchingAgents(withPanes, "pane-unknown")).toEqual([]);
  });

  it("leaves names first and ignores a projection the CLI cannot read", () => {
    const named = { ...withPanes, agents: [...withPanes.agents, agent("agent-odd", "pane-stale", "alpha")] };
    expect(matchingAgents(named, "pane-stale")).toEqual([named.agents[3]]);
    const unreadable = { ...registry, clientPresentation: { ...withPanes.clientPresentation, schemaVersion: 99 } };
    expect(matchingAgents(unreadable, "pane-stale")).toEqual([]);
  });
});

describe("an Agent's qualified name", () => {
  it("qualifies an Agent by project and display name", () => {
    expect(qualifiedAgentName({ ...live, displayName: "Code reviewer" })).toBe("alpha/Code reviewer");
    expect(qualifiedAgentName({ name: "session-1" })).toBe("session-1");
  });
});

describe("the app's Agent list the CLI loads", () => {
  // The app writer's layout, as the shared vector holds it.
  const [header, presentation, open] = readFileSync(
    new URL("./fixtures/agent-registry-line-v1.json", import.meta.url),
    "utf8",
  ).split("\n");
  const written = (agents) => {
    const path = join(mkdtempSync(join(tmpdir(), "client-registry-")), "agents.json");
    writeFileSync(
      path,
      `${[header, presentation, open, ...agents.map((line, index) => (index < agents.length - 1 ? `${line},` : line)), "]}"].join("\n")}\n`,
    );
    return path;
  };

  it("finds one Agent among 600 that take more than 512 KiB", () => {
    const agents = Array.from({ length: 600 }, (_, index) =>
      JSON.stringify({ ...agent(`agent-${index}`, `worker-${index}`, "alpha"), displayName: `Worker ${index} ${"x".repeat(900)}` }),
    );
    const projection = loadSessionClientProjection({ registryPath: written(agents) });
    expect(projection.state).toBe("available");
    expect(projection.agents).toHaveLength(600);
    expect(matchingAgents(projection, "alpha/worker-517").map((found) => found.id)).toEqual(["agent-517"]);
  });

  it("says partial when an Agent couldn't be read, and lists the rest", () => {
    const projection = loadSessionClientProjection({
      registryPath: written([JSON.stringify(live), '{"id":"cut']),
    });
    expect(projection.state).toBe("partial");
    expect(projection.agents.map((found) => found.id)).toEqual(["agent-live"]);
  });
});

describe("the beginning of an Agent or Session ID (#2924)", () => {
  const first = agent("agent-970661a0b1c2d3e4f5a6b7c8d9e0f1a2", "builder", "alpha",
    "runtime-native-4ab3cdef00000000000000000000ff01");
  const second = agent("agent-970661ffb1c2d3e4f5a6b7c8d9e0f1a2", "builder", "beta");
  const lead = agent("agent-1ead0000000000000000000000000001", "lead", "alpha", "session-lead");
  const ids = { agents: [first, second, lead] };

  it("selects the one Agent whose ID or Session ID starts with it, with or without its kind", () => {
    expect(matchingAgents(ids, "970661a0")).toEqual([first]);
    expect(matchingAgents(ids, "agent-970661a0")).toEqual([first]);
    expect(matchingAgents(ids, "4ab3cdef")).toEqual([first]);
    expect(matchingAgents(ids, "runtime-native-4ab3cd")).toEqual([first]);
  });

  it("selects every Agent a beginning fits, never only the caller's project's", () => {
    expect(matchingAgents(ids, "970661", { callerSessionId: "session-lead" })).toEqual([first, second]);
  });

  it("selects none for a beginning nothing fits, one shorter than 6, or one of another kind", () => {
    expect(matchingAgents(ids, "abcdef12")).toEqual([]);
    expect(matchingAgents(ids, "97066")).toEqual([]);
    expect(matchingAgents(ids, "session-970661a0")).toEqual([]);
  });

  it("lets a name that looks like a beginning win", () => {
    const named = agent("agent-12345678aaaaaaaaaaaaaaaaaaaaaaaa", "970661a0", "gamma");
    expect(matchingAgents({ agents: [...ids.agents, named] }, "970661a0")).toEqual([named]);
  });
});
