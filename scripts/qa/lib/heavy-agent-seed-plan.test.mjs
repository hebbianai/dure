import { describe, expect, test } from "vitest";
import {
  durationStats,
  launchFailure,
  ROLE_DISPLAY_STATE,
  SEED_DEFAULTS,
  seedConfig,
  seedCountFailures,
  seedingStop,
  seedPlan,
} from "./heavy-agent-seed-plan.mjs";

const count = (agents, predicate) => agents.filter(predicate).length;

describe("heavy agent seed settings", () => {
  test("default to a few hundred agents, tens of them live, over a few projects and Spaces", () => {
    expect(seedConfig({})).toEqual(SEED_DEFAULTS);
    expect(SEED_DEFAULTS).toMatchObject({ agents: 300, working: 20, projects: 4, spaces: 6 });
  });

  test("read whole numbers from the environment", () => {
    const config = seedConfig({
      DURE_QA_SEED_AGENTS: "50",
      DURE_QA_SEED_WORKING: " 5 ",
      DURE_QA_SEED_WAITING: "0",
      DURE_QA_SEED_SPACES: "2",
      DURE_QA_SEED_IDLE_VIEW: "work",
    });
    expect(config).toMatchObject({ agents: 50, working: 5, waiting: 0, spaces: 2, idleView: "work" });
  });

  test.each([
    ["DURE_QA_SEED_AGENTS", "0"],
    ["DURE_QA_SEED_AGENTS", "3000"],
    ["DURE_QA_SEED_WORKING", "-1"],
    ["DURE_QA_SEED_WORKING", "2.5"],
    ["DURE_QA_SEED_SPACES", "64"],
    ["DURE_QA_SEED_MAX_FAILED_LAUNCHES", "0"],
    ["DURE_QA_SEED_DEADLINE_MINUTES", "0"],
    ["DURE_QA_SEED_IDLE_SECONDS", "1"],
    ["DURE_QA_SEED_IDLE_VIEW", "files"],
  ])("refuse %s=%s", (variable, value) => {
    expect(() => seedConfig({ [variable]: value })).toThrow(variable);
  });

  test("refuse more live agents or panes than agents", () => {
    expect(() => seedConfig({ DURE_QA_SEED_AGENTS: "30", DURE_QA_SEED_WORKING: "20", DURE_QA_SEED_WAITING: "20" }))
      .toThrow("exceed DURE_QA_SEED_AGENTS");
    expect(() => seedConfig({ DURE_QA_SEED_AGENTS: "45", DURE_QA_SEED_STOPPED_PANES: "10" }))
      .toThrow("exceed DURE_QA_SEED_AGENTS");
  });

  test("leave the app's own Space room in the Space list the CLI reads", () => {
    expect(seedConfig({ DURE_QA_SEED_SPACES: "63" }).spaces).toBe(63);
    expect(() => seedConfig({ DURE_QA_SEED_SPACES: "64" })).toThrow("from 1 to 63");
  });

  test("bound the working stand-ins' tool calls a second", () => {
    expect(seedConfig({ DURE_QA_SEED_WORKING: "100", DURE_QA_SEED_TOOL_SECONDS: "20" }).working).toBe(100);
    expect(() => seedConfig({ DURE_QA_SEED_AGENTS: "300", DURE_QA_SEED_WORKING: "200", DURE_QA_SEED_WAITING: "0",
      DURE_QA_SEED_STOPPED_PANES: "0", DURE_QA_SEED_SPACES: "10", DURE_QA_SEED_TOOL_SECONDS: "1" }))
      .toThrow("200 calls a second; at most 5");
  });

  test("refuse a layout the app's Space list cannot hold", () => {
    expect(() => seedConfig({
      DURE_QA_SEED_AGENTS: "600", DURE_QA_SEED_WORKING: "200", DURE_QA_SEED_WAITING: "200",
      DURE_QA_SEED_STOPPED_PANES: "112", DURE_QA_SEED_SPACES: "63", DURE_QA_SEED_TOOL_SECONDS: "60",
    })).toThrow("512 panes; the app holds 128 in a Space and 511 in all");
    expect(() => seedConfig({
      DURE_QA_SEED_AGENTS: "300", DURE_QA_SEED_WORKING: "100", DURE_QA_SEED_WAITING: "40",
      DURE_QA_SEED_SPACES: "1", DURE_QA_SEED_TOOL_SECONDS: "20",
    })).toThrow("128 in a Space");
  });
});

describe("heavy agent seed layout", () => {
  const plan = seedPlan(SEED_DEFAULTS);

  test("creates every agent once, with the counts asked for", () => {
    expect(plan.agents).toHaveLength(300);
    expect(new Set(plan.agents.map((agent) => agent.name)).size).toBe(300);
    expect(count(plan.agents, (agent) => agent.role === "working")).toBe(20);
    expect(count(plan.agents, (agent) => agent.role === "waiting")).toBe(20);
    expect(count(plan.agents, (agent) => agent.role === "stopped")).toBe(260);
    expect(plan.expected).toMatchObject({ agents: 300, working: 20, waiting: 20, stopped: 260, panes: 52, headless: 248 });
  });

  test("gives every live agent a pane and keeps most stopped agents headless", () => {
    for (const agent of plan.agents) {
      if (agent.role !== "stopped") expect(agent.space, agent.name).not.toBeNull();
    }
    expect(count(plan.agents, (agent) => agent.role === "stopped" && agent.space)).toBe(12);
  });

  test("starts every agent with a pane before the headless ones", () => {
    const firstHeadless = plan.agents.findIndex((agent) => agent.space === null);
    expect(plan.agents.slice(firstHeadless).every((agent) => agent.space === null)).toBe(true);
    expect(firstHeadless).toBe(52);
  });

  test("spreads panes evenly over the Spaces, each with working, waiting and stopped agents", () => {
    expect(Object.values(plan.expected.panesPerSpace)).toEqual([9, 9, 9, 9, 8, 8]);
    for (const space of plan.spaces) {
      const roles = new Set(plan.agents.filter((agent) => agent.space === space.key).map((agent) => agent.role));
      expect([...roles].sort(), space.name).toEqual(["stopped", "waiting", "working"]);
    }
  });

  test("puts a Space's agents in that Space's project and spreads the rest over every project", () => {
    expect(plan.projects.map((project) => project.id)).toEqual(["seed-api", "seed-web", "seed-mobile", "seed-infra"]);
    expect(plan.spaces.map((space) => space.project))
      .toEqual(["seed-api", "seed-web", "seed-mobile", "seed-infra", "seed-api", "seed-web"]);
    for (const agent of plan.agents.filter((candidate) => candidate.space)) {
      expect(agent.project).toBe(plan.spaces.find((space) => space.key === agent.space).project);
    }
    const headless = plan.agents.filter((agent) => agent.space === null);
    for (const project of plan.projects) {
      expect(count(headless, (agent) => agent.project === project.id)).toBe(62);
    }
  });

  test("starts each role with the stand-in's scenario", () => {
    const prompts = Object.fromEntries(plan.agents.map((agent) => [agent.role, agent.prompt]));
    expect(prompts).toEqual({ working: "work 20", waiting: "ok", stopped: "exit 0" });
  });

  test("names more Spaces and projects than it has words for", () => {
    const wide = seedPlan(seedConfig({ DURE_QA_SEED_PROJECTS: "10", DURE_QA_SEED_SPACES: "10" }));
    expect(wide.projects.at(-1)).toEqual({ id: "seed-project-10", directory: "projects/project-10" });
    expect(wide.spaces.at(-1).name).toBe("Space 10");
  });
});

describe("heavy agent seed count check", () => {
  const plan = seedPlan(seedConfig({
    DURE_QA_SEED_AGENTS: "10", DURE_QA_SEED_WORKING: "2", DURE_QA_SEED_WAITING: "1",
    DURE_QA_SEED_STOPPED_PANES: "1", DURE_QA_SEED_SPACES: "2",
  }));
  const shown = () => ({
    listed: 10,
    roles: { working: { working: 2 }, waiting: { waiting: 1 }, stopped: { exited: 7 } },
    spaces: { "space-1": 2, "space-2": 2 },
  });

  test("passes when the app shows the whole seed", () => {
    expect(seedCountFailures(plan, shown())).toEqual([]);
  });

  test("says which agents the app does not list or shows in another state", () => {
    const observed = shown();
    observed.listed = 9;
    observed.roles.working = { working: 1, connecting: 1 };
    observed.roles.stopped = { exited: 6, waiting: 1 };
    expect(seedCountFailures(plan, observed)).toEqual([
      "the app lists 9 of the 10 registered agents",
      "1 of 2 working agents read working (1 connecting)",
      "6 of 7 stopped agents read exited (1 waiting)",
    ]);
  });

  test("counts against the agents that registered, so an unregistered one is not reported twice", () => {
    const registered = plan.agents.slice(0, -1);
    expect(plan.agents.at(-1).role).toBe("stopped");
    const observed = shown();
    observed.listed = 9;
    observed.roles.stopped = { exited: 6 };
    expect(seedCountFailures(plan, observed, registered)).toEqual([]);
    expect(seedCountFailures(plan, observed)).toHaveLength(2);
  });

  test("says which Space is missing panes", () => {
    const observed = shown();
    delete observed.spaces["space-2"];
    observed.spaces["space-1"] = 1;
    expect(seedCountFailures(plan, observed)).toEqual([
      "Space Release holds 1 panes, not 2",
      "Space Billing holds no panes, not 2",
    ]);
  });

  test("checks the display state the status mark draws for each role", () => {
    expect(ROLE_DISPLAY_STATE).toEqual({ working: "working", waiting: "waiting", stopped: "exited" });
  });
});

test("duration stats give the median, 95th percentile and maximum", () => {
  expect(durationStats([])).toEqual({ count: 0, medianMs: null, p95Ms: null, maxMs: null });
  expect(durationStats(Array.from({ length: 20 }, (_, index) => (index + 1) * 100)))
    .toEqual({ count: 20, medianMs: 1000, p95Ms: 1900, maxMs: 2000 });
});

describe("heavy agent seed launches", () => {
  const working = { name: "work-001", role: "working", space: "space-1" };
  const stopped = { name: "done-120", role: "stopped", space: null };
  const registered = { status: 0, agentId: "agent-1", sessionId: "session-1", state: "succeeded", error: null };

  test("a Run that registered its agent and opened its pane is no failure", () => {
    expect(launchFailure(working, registered)).toBeNull();
    // A stopped stand-in may end before its Run reports success.
    expect(launchFailure(stopped, { ...registered, status: 1, state: "failed" })).toBeNull();
  });

  test("names an agent that did not register, with what its Run said", () => {
    expect(launchFailure(stopped, { status: 1, agentId: null, sessionId: null, state: "failed", error: { code: "provider_exited" } }))
      .toBe('done-120 (stopped) did not register: exit 1, failed, {"code":"provider_exited"}');
    expect(launchFailure(working, { status: 2, agentId: "agent-1", sessionId: null, state: null, error: null }))
      .toBe("work-001 (working) did not register: exit 2");
  });

  test("names an agent whose planned pane did not open", () => {
    expect(launchFailure(working, { ...registered, status: 3 })).toBe("work-001 (working) registered but its pane did not open");
    expect(launchFailure(stopped, { ...registered, status: 3 })).toBeNull();
  });

  test("seeding stops after too many failed launches or at its deadline", () => {
    const config = seedConfig({ DURE_QA_SEED_MAX_FAILED_LAUNCHES: "3", DURE_QA_SEED_DEADLINE_MINUTES: "2" });
    const at = (failed, minutes) => seedingStop({ failed, startedAtMs: 1_000, nowMs: 1_000 + minutes * 60_000, config });
    expect(at(2, 1.9)).toBeNull();
    expect(at(3, 0)).toBe("3 launches failed (DURE_QA_SEED_MAX_FAILED_LAUNCHES=3)");
    expect(at(0, 2)).toBe("seeding passed its 2 min deadline (DURE_QA_SEED_DEADLINE_MINUTES)");
  });
});
