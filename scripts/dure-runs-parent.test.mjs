import { describe, expect, it, vi } from "vitest";
import { AGENT_MANAGER_CAPABILITY, AGENT_MANAGER_SERVERS_CAPABILITY } from "../cli/lib/agent-manager-choice.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions, runsCommandExitCode } from "../cli/lib/runs-command.mjs";

const notices = "agent_manager.notices.v1";
const agent = (id, name, project = "catchtype") =>
  ({ id, name, displayName: name, project, sessionId: `session-${id}`, provider: "claude" });
const REGISTRY = {
  state: "available",
  agents: [
    agent("agent-lead", "batch-lead"),
    agent("agent-w1", "worker-1"),
    agent("agent-w2", "worker-2"),
    agent("agent-twin-a", "twin"),
    agent("agent-twin-b", "twin"),
  ],
};

/** A backend answering `agent_manager.choose` the way the control plane
 * does, or refusing it with `refusal`. No app is running. */
function fixtureBackend({ capabilities = [AGENT_MANAGER_CAPABILITY, notices], refusal, answer } = {}) {
  const requestBackend = vi.fn(async (_profile, envelope) => {
    if (refusal) {
      throw new BackendTransportError("backend_transport_remote_error", { details: { code: refusal } });
    }
    const { agentIds, managerChoice } = envelope.body;
    return { result: answer ?? { schemaVersion: 1, managerChoice,
      agents: agentIds.map((agentId) => ({ agentId, changed: agentId !== "agent-w2" })) } };
  });
  const backend = { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } } };
  return { requestBackend, backend };
}

async function runsParent(args, fixture = fixtureBackend(), registry = REGISTRY) {
  const opts = parseRunsOptions(["parent", ...args]);
  const report = await collectRunsCommand({ opts, resolveBackend: async () => fixture.backend,
    requestBackend: fixture.requestBackend, loadRegistry: () => registry });
  return { report, requests: fixture.requestBackend.mock.calls.map(([, envelope]) => envelope) };
}

describe("dure runs parent", () => {
  it("records agents named as dure run --parent names them under the parent, through the backend", async () => {
    const { report, requests } = await runsParent(["worker-1", "catchtype/worker-2", "session-agent-w1",
      "--parent", "batch-lead"]);
    expect(requests).toEqual([{
      requestId: expect.any(String),
      operation: "agent_manager.choose",
      requiredCapabilities: [notices],
      body: { schemaVersion: 1, caller: null, agentIds: ["agent-w1", "agent-w2"], managerChoice: { agentId: "agent-lead" } },
    }]);
    const lead = { agentId: "agent-lead", name: "batch-lead", listed: true };
    expect(report).toEqual({
      schemaVersion: 1, apiVersion: "dure.runs/v1", action: "parent", ok: true,
      managerChoice: { agentId: "agent-lead" },
      parent: lead,
      agents: [
        { agentId: "agent-w1", name: "worker-1", listed: true, changed: true, manager: lead },
        { agentId: "agent-w2", name: "worker-2", listed: true, changed: false, manager: lead },
      ],
    });
    expect(formatRunsCommand(report)).toBe("worker-1: now under batch-lead\nworker-2: already under batch-lead\n" +
      "Child results and dure wait --children follow the new parent.");
  });

  it("works while the app is closed: exact Agent IDs need no Agent list", async () => {
    const { report, requests } = await runsParent(["agent-unlisted", "--parent", "agent-lead-2"], undefined,
      { state: "absent", agents: [] });
    expect(requests[0].body).toEqual({ schemaVersion: 1, caller: null, agentIds: ["agent-unlisted"],
      managerChoice: { agentId: "agent-lead-2" } });
    expect(report).toMatchObject({ ok: true, agents: [{ agentId: "agent-unlisted", name: "agent-unlisted",
      changed: true, manager: { agentId: "agent-lead-2", name: "agent-lead-2" } }] });
    // With no Agent list to ask, nothing says whether the app lists them.
    expect(report.agents[0]).not.toHaveProperty("listed");
    expect(formatRunsCommand(report)).not.toContain("Agent list");
  });

  it("says which side the app's Agent list does not hold, as the Work view shows only listed agents", async () => {
    const { report } = await runsParent(["agent-scheduled", "--parent", "session-agent-lead"]);
    expect(report).toMatchObject({ ok: true, parent: { agentId: "agent-lead", name: "batch-lead", listed: true },
      agents: [{ agentId: "agent-scheduled", name: "agent-scheduled", listed: false, changed: true }] });
    expect(formatRunsCommand(report).split("\n")).toEqual([
      "agent-scheduled: now under batch-lead",
      "Child results and dure wait --children follow the new parent.",
      "agent-scheduled is not in the app's Agent list, so the Work view shows this only once the app lists it: " +
        "dure runs open agent-scheduled --space <space-id>",
    ]);

    const { report: underUnlisted } = await runsParent(["worker-1", "--parent", "agent-other-lead",
      "--backend", "remote"]);
    expect(underUnlisted).toMatchObject({ ok: true, backendProfileId: "remote",
      parent: { agentId: "agent-other-lead", listed: false }, agents: [{ agentId: "agent-w1", listed: true }] });
    expect(formatRunsCommand(underUnlisted).split("\n").at(-1)).toBe("agent-other-lead is not in the app's Agent " +
      "list, so the Work view shows this only once the app lists it: dure runs open agent-other-lead --backend " +
      "remote --space <space-id>");
  });

  it("puts an agent at the top level with --no-parent", async () => {
    const { report, requests } = await runsParent(["agent-w1", "--no-parent"]);
    expect(requests[0].body).toEqual({ schemaVersion: 1, caller: null, agentIds: ["agent-w1"], managerChoice: { topLevel: true } });
    expect(formatRunsCommand(report)).toBe("worker-1 is at the top level now.");
  });

  it("names the retained recipient of each top-level worker except those with notices off", async () => {
    const { report } = await runsParent(["agent-w1", "agent-w2", "--no-parent"], fixtureBackend({
      answer: { schemaVersion: 1, managerChoice: { topLevel: true },
        agents: [{ agentId: "agent-w1", changed: true }, { agentId: "agent-w2", changed: true }],
        noticeParents: { "agent-w1": "agent-lead" }, names: { "agent-lead": "Sam" }, leadsNotTold: ["agent-w2"] },
    }));
    expect(formatRunsCommand(report)).toBe("worker-1 is at the top level now. Its results still go to Sam.\n" +
      "worker-2 is at the top level now.");
  });

  it("can still name a top-level worker's recipient from the app list", async () => {
    const { report } = await runsParent(["agent-w1", "--no-parent"], fixtureBackend({
      answer: { schemaVersion: 1, managerChoice: { topLevel: true },
        agents: [{ agentId: "agent-w1", changed: true }], noticeParents: { "agent-w1": "agent-lead" } },
    }));
    expect(formatRunsCommand(report)).toBe("worker-1 is at the top level now. Its results still go to batch-lead.");
  });

  it("puts an agent back under the parent its Run recorded with --run-parent", async () => {
    const { report, requests } = await runsParent(["worker-1", "--run-parent"]);
    expect(requests[0].body).toEqual({ schemaVersion: 1, caller: null, agentIds: ["agent-w1"], managerChoice: { runParent: true } });
    expect(report).toMatchObject({ ok: true, managerChoice: { runParent: true }, parent: null,
      agents: [{ agentId: "agent-w1", manager: null }] });
    expect(formatRunsCommand(report).split("\n")[0]).toBe("worker-1: now back under the parent its Run recorded");
  });

  it("explains the backend's refusal, and checks its receipt", async () => {
    const { report: refused } = await runsParent(["batch-lead", "--parent", "worker-1"],
      fixtureBackend({ refusal: "agent_manager_manager_below" }));
    expect(refused).toMatchObject({ ok: false, error: { code: "agent_manager_manager_below",
      message: "The manager is below an agent being moved, which would close a loop. Move the manager out from " +
        "under it first." } });
    expect(runsCommandExitCode(refused)).not.toBe(0);

    const { report: unknown } = await runsParent(["worker-1", "--no-parent"],
      fixtureBackend({ refusal: "agent_manager_agent_not_found" }));
    expect(unknown.error.message).toContain("--backend");

    const { report: unconfirmed } = await runsParent(["worker-1", "--no-parent"],
      fixtureBackend({ answer: { schemaVersion: 1, managerChoice: { topLevel: true }, agents: [] } }));
    expect(unconfirmed).toMatchObject({ ok: false, error: { code: "agent_manager_response_invalid" } });

    const { report: busy } = await runsParent(["worker-1", "--no-parent"],
      fixtureBackend({ refusal: "backend_busy" }));
    expect(busy).toMatchObject({ ok: false, error: { code: "backend_busy", remoteCode: "backend_busy" } });
  });

  it("refuses a manager the app's Agent list puts in another project, as the Work view offers none", async () => {
    const fixture = fixtureBackend();
    const registry = { ...REGISTRY, agents: [...REGISTRY.agents, agent("agent-api", "api-lead", "api")] };
    const { report } = await runsParent(["worker-1", "--parent", "api-lead"], fixture, registry);
    expect(report).toMatchObject({ ok: false, error: { code: "manager_other_project" } });
    expect(fixture.requestBackend).not.toHaveBeenCalled();
  });

  it("asks the backend nothing when a side is not exactly one Agent, or the backend predates manager links", async () => {
    const fixture = fixtureBackend();
    const { report: missing } = await runsParent(["worker 9", "--parent", "batch-lead"], fixture);
    expect(missing).toMatchObject({ ok: false, error: { code: "agent_not_found" } });
    const { report: ambiguous } = await runsParent(["worker-1", "--parent", "twin"], fixture);
    expect(ambiguous).toMatchObject({ ok: false, error: { code: "manager_ambiguous",
      message: "2 Agents match twin. Use an Agent ID." } });
    expect(fixture.requestBackend).not.toHaveBeenCalled();

    const older = fixtureBackend({ capabilities: [] });
    const { report: outdated } = await runsParent(["worker-1", "--no-parent"], older);
    expect(outdated).toMatchObject({ ok: false, error: { code: "backend_capability_missing" } });
    expect(older.requestBackend).not.toHaveBeenCalled();
  });

  it("takes exactly one of --parent and --no-parent, and no other action takes them", () => {
    expect(parseRunsOptions(["parent", "w1", "w2", "--parent", "lead", "--backend", "remote", "--json"]))
      .toMatchObject({ rest: ["parent", "w1", "w2"], parent: "lead", backend: "remote", json: true });
    expect(parseRunsOptions(["parent", "w1", "--no-parent"])).toMatchObject({ noParent: true });
    for (const args of [["parent", "w1", "--no-parent", "--project", "dure"], ["show", "w1", "--parent", "lead"],
      ["notify", "w1", "--no-parent"], ["show", "w1", "--run-parent"]]) {
      expect(() => parseRunsOptions(args), args.join(" ")).toThrow(expect.objectContaining({ code: "runs_request_invalid" }));
    }
  });

  it.each([
    [["worker-1"]],
    [["worker-1", "--parent", "batch-lead", "--no-parent"]],
    [["worker-1", "--no-parent", "--run-parent"]],
    [["worker-1", "--parent", "batch-lead", "--run-parent"]],
    [["--parent", "batch-lead"]],
    [["worker-1", "--parent", ""]],
  ])("refuses %j without asking the backend", async (args) => {
    const fixture = fixtureBackend();
    const { report } = await runsParent(args, fixture);
    expect(report).toMatchObject({ ok: false, error: { code: "runs_request_invalid" } });
    expect(fixture.requestBackend).not.toHaveBeenCalled();
  });
});

describe("dure runs parent for an agent of a server", () => {
  const placed = (entry, backendProfileId) =>
    ({ ...entry, interactionProfile: { kind: "structured_protocol", backendProfileId } });
  const registry = { state: "available", agents: [
    placed(agent("agent-here", "lead-here", "dure"), "local"),
    placed(agent("agent-two", "lead-two", "dure"), "local"),
    placed(agent("agent-there", "lead-there", "dure-server"), "build-box"),
    placed(agent("agent-w1", "worker", "dure-server"), "build-box"),
    placed({ ...agent("silent", "quiet", "dure-server"), leadNotTold: true }, "build-box"),
    { ...agent("agent-host", "host-worker", "dure-server"),
      runtimeBinding: { source: "ssh", hostId: "host-1", sessionId: "session-h", workspaceId: "workspace-h" } },
  ] };
  const server = { profile: { id: "build-box", transport: { kind: "ssh" },
    expected: { capabilities: [AGENT_MANAGER_CAPABILITY, notices] } } };

  /** Who was asked to record what, with this computer's backend declaring
   * `capabilities`, or missing when there is none. */
  async function move(args, { capabilities = [AGENT_MANAGER_CAPABILITY, AGENT_MANAGER_SERVERS_CAPABILITY, notices],
    here = { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } } }, on = server,
    unchanged, away, unknown = false, moved = "worker" } = {}) {
    const requestBackend = vi.fn(async (profile, { body }) => {
      if (profile.id === away) throw new BackendTransportError("backend_transport_unreachable");
      if (unknown) {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_manager_agent_not_found" } });
      }
      return { result: { schemaVersion: 1, managerChoice: body.managerChoice,
        agents: body.agentIds.map((agentId) => ({ agentId, changed: profile.id !== unchanged })) } };
    });
    const opts = parseRunsOptions(["parent", moved, ...args]);
    const report = await collectRunsCommand({ opts, resolveBackend: async () => on,
      resolveAppBackend: async () => here, requestBackend, loadRegistry: () => registry });
    return { report, asked: requestBackend.mock.calls.map(([profile, { body, requiredCapabilities }]) =>
      [profile.id, requiredCapabilities, body.profileId, body.managerChoice]) };
  }
  it("names the server whose Dure needs updating", async () => {
    const on = { profile: { ...server.profile, transport: { kind: "ssh", host: "studio" },
      expected: { capabilities: [AGENT_MANAGER_CAPABILITY] } } };
    const { report } = await move(["--parent", "lead-there"], { on });
    expect(formatRunsCommand(report)).toContain("worker moved in the list only. Update Dure on studio so its results follow the move.");
  });

  it("reports that a server worker with notices off tells nobody", async () => {
    const { report } = await move(["--parent", "lead-here"], { moved: "quiet" });
    expect(formatRunsCommand(report)).toContain("quiet moved in the list only. It tells nobody of its results.");
  });

  const letGo = ["local", [AGENT_MANAGER_SERVERS_CAPABILITY], "build-box", { runParent: true }];

  it("goes under an agent of this computer by this computer's record alone", async () => {
    const { report, asked } = await move(["--parent", "lead-here"]);
    expect(asked).toEqual([["local", [AGENT_MANAGER_SERVERS_CAPABILITY], "build-box", { agentId: "agent-here" }]]);
    expect(report).toMatchObject({ ok: true, agents: [{ agentId: "agent-w1", changed: true }] });
    expect(formatRunsCommand(report)).toContain("worker: now under lead-here");
    expect(formatRunsCommand(report)).toContain("worker moved in the list only. Its results don't follow the move.");
    // The server isn't asked, so it may be too old to record a move itself.
    const old = { profile: { ...server.profile, expected: { capabilities: [] } } };
    expect((await move(["--parent", "lead-here"], { on: old })).report.ok).toBe(true);
  });

  it("is let go of here when it goes anywhere on its server", async () => {
    const onServer = (choice) => ["build-box", [notices], undefined, choice];
    const old = { profile: { ...server.profile, expected: { capabilities: [] } } };
    for (const [args, choice, ok] of [
      [["--no-parent"], { topLevel: true }, false],
      [["--run-parent"], { runParent: true }, true],
    ]) {
      const { report, asked } = await move(args, { unchanged: "build-box" });
      expect(asked).toEqual([letGo, onServer(choice)]);
      // The server already had it there, but it was shown under one here.
      expect(report.agents[0].changed).toBe(true);
      // Release the local listing even if we cannot reach the server.
      const away = await move(args, { away: "build-box" });
      expect(away).toMatchObject({ asked: [letGo, onServer(choice)], report: { ok: false } });
      expect(await move(args, { on: old })).toMatchObject({ asked: [letGo], report: { ok } });
    }
    // Under another there, a server that doesn't record it changes nothing here.
    const there = onServer({ agentId: "agent-there" });
    expect((await move(["--parent", "lead-there"])).asked).toEqual([there, letGo]);
    expect((await move(["--parent", "lead-there"], { away: "build-box" })).asked).toEqual([there]);
  });

  it("says which backend could not be asked, and doesn't call a move done that may not show", async () => {
    const report = { ok: false, error: { code: "backend_transport_unreachable",
      message: expect.stringMatching(/^This computer's backend: /) } };
    expect(await move(["--parent", "lead-there"], { away: "local" })).toMatchObject({ report });
    const here = { error: new BackendTransportError("backend_transport_unreachable") };
    expect(await move(["--parent", "lead-there"], { here })).toMatchObject({ asked: [], report });
  });

  it("names the backend to select when the app's Agent list places the agent on another", async () => {
    const elsewhere = (name, id) => ({ asked: [], report: { ok: false, error: { code: "agent_manager_agent_not_found",
      message: `${name} runs on backend ${id}. Repeat the command with --backend ${id}.` } } });
    const local = { profile: { id: "local", transport: { kind: "local" },
      expected: { capabilities: [AGENT_MANAGER_CAPABILITY, notices] } } };
    // Without --backend, before the projects of the two sides are compared.
    expect(await move(["--parent", "lead-here"], { on: local })).toMatchObject(elsewhere("worker", "build-box"));
    expect(await move(["--parent", "lead-here"], { moved: "lead-two" })).toMatchObject(elsewhere("lead-two", "local"));
    // Also when the backend itself is the one to say so.
    const { report } = await move(["--no-parent"], { on: local, unknown: true });
    expect(report).toMatchObject(elsewhere("worker", "build-box").report);
    const { report: mixed } = await move(["lead-two", "--parent", "lead-here"], { on: local });
    expect(mixed.error.message).toBe("worker runs on backend build-box. " +
      "Move the agents of each backend in a command of their own, with --backend.");
  });

  it("is moved by the backend that has it, wherever the app's Agent list places it", async () => {
    // The list names only the SSH host; or another profile of the same server;
    // or a local profile of another ID than the app's.
    expect((await move(["--parent", "lead-here"], { moved: "host-worker" })).report.ok).toBe(true);
    const second = { profile: { ...server.profile, id: "build-box-2" } };
    expect((await move(["--parent", "lead-there"], { on: second })).report.ok).toBe(true);
    const dev = { profile: { id: "build-box", transport: { kind: "local" },
      expected: { capabilities: [AGENT_MANAGER_CAPABILITY, notices] } } };
    expect((await move(["--parent", "lead-there"], { on: dev })).report.ok).toBe(true);
    expect((await move(["--no-parent"], { on: dev, unknown: true })).report.error.message)
      .toContain("Select the backend that runs it with --backend.");
  });

  it("moves on its server as before where this computer has no such record", async () => {
    const older = await move(["--no-parent"], { capabilities: [AGENT_MANAGER_CAPABILITY] });
    expect(older.report.ok).toBe(true);
    expect(older.asked.map(([backend]) => backend)).toEqual(["build-box"]);
    const { report, asked } = await move(["--parent", "lead-here"], { capabilities: [AGENT_MANAGER_CAPABILITY] });
    expect(asked).toEqual([]);
    expect(report).toMatchObject({ ok: false, error: { code: "backend_capability_missing",
      message: expect.stringContaining("Backend local can't record where agents go") } });
  });
});

it("keeps listing moves on an older backend and identifies the caller on a newer one", async () => {
  const older = fixtureBackend({ capabilities: [AGENT_MANAGER_CAPABILITY] });
  const legacy = await runsParent(["worker-1", "--parent", "batch-lead"], older);
  expect(legacy.report.ok).toBe(true);
  expect(legacy.requests[0].body).not.toHaveProperty("caller");
  expect(formatRunsCommand(legacy.report)).toContain("worker-1 moved in the list only. Update Dure on this computer so its results follow the move.");
  expect(formatRunsCommand(legacy.report)).not.toContain("follow the new parent");
});

it("reports only top level on a backend without notice moves", async () => {
  const older = fixtureBackend({ capabilities: [AGENT_MANAGER_CAPABILITY] });
  const { report } = await runsParent(["worker-1", "--no-parent"], older);
  expect(formatRunsCommand(report)).toBe("worker-1 is at the top level now.");
});

it("names the starter only for a known client parent without a name", async () => {
  const fixture = fixtureBackend({ answer: { schemaVersion: 1, managerChoice: { runParent: true },
    agents: [{ agentId: "agent-w1", changed: true }], unchangedResults: ["agent-w1"],
    noticeParents: { "agent-w1": "other-computer" } } });
  const { report } = await runsParent(["worker-1", "--run-parent"], fixture);
  expect(formatRunsCommand(report)).toContain("worker-1 moved in the list only. Its results still go to the agent that started it.");
});

it("names the new parent when notices are off", async () => {
  const f = fixtureBackend({ capabilities: [AGENT_MANAGER_CAPABILITY, "agent_manager.notices.v1"],
    answer: { schemaVersion: 1, managerChoice: { agentId: "agent-lead" },
      agents: [{ agentId: "agent-w1", changed: true }], leadsNotTold: ["agent-w1"] } });
  const { requests, report } = await runsParent(["worker-1", "--parent", "batch-lead"], f);
  expect(requests[0].body.caller).toBeNull();
  expect(formatRunsCommand(report)).toContain("worker-1 moved. Its notices are off, so batch-lead won't hear from it.");
  expect(formatRunsCommand(report)).not.toContain("follow the new parent");
});

it("does not promise results for a worker without a Run parent", async () => {
  const fixture = fixtureBackend({ answer: { schemaVersion: 1, managerChoice: { agentId: "agent-lead" },
    agents: [{ agentId: "agent-w1", changed: true }], listingOnly: ["agent-w1"] } });
  const { report } = await runsParent(["worker-1", "--parent", "batch-lead"], fixture);
  expect(formatRunsCommand(report)).toContain("worker-1 moved in the list only. It tells nobody of its results.");
  expect(formatRunsCommand(report)).not.toContain("follow the new parent");
});

it("names the current parent and worker by name and ID in a refusal", async () => {
  const fixture = fixtureBackend();
  const details = remoteRefusalDetails(fixture.backend.profile, {code:"agent_manager_not_parent",
    details:{parentId:"agent-lead",parentName:"batch-lead",workerId:"agent-w1",workerName:"worker-1"}});
  fixture.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_remote_error",{details}));
  const { report } = await runsParent(["worker-1","--no-parent"],fixture);
  expect(report.error.message).toBe("Only batch-lead (agent-lead) or the person in Work can move worker-1 (agent-w1).");
});

it("keeps a client parent's destination with every placement", async () => {
  for (const [args, managerChoice] of [
    [["--parent", "batch-lead"], { agentId: "agent-lead" }],
    [["--no-parent"], { topLevel: true }],
    [["--run-parent"], { runParent: true }],
  ]) {
    const fixture = fixtureBackend({ answer: { schemaVersion: 1, managerChoice,
      agents: [{ agentId: "agent-w1", changed: true }], unchangedResults: ["agent-w1"], noticeParents: { "agent-w1": "agent-w2" } } });
    const { report } = await runsParent(["worker-1", ...args], fixture);
    expect(formatRunsCommand(report)).toContain("worker-1 moved in the list only. Its results still go to worker-2.");
    expect(formatRunsCommand(report)).not.toContain("follow the new parent");
  }
});

it("uses the names returned by the backend for each worker", async () => {
  const fixture = fixtureBackend({ answer: { schemaVersion: 1, managerChoice: { runParent: true },
    agents: ["agent-w1", "agent-w2"].map((agentId) => ({ agentId, changed: true })),
    unchangedResults: ["agent-w1"], leadsNotTold: ["agent-w2"],
    noticeParents: { "agent-w1": "a", "agent-w2": "b" }, names: { a: "Sam", b: "Lee" } } });
  const { report } = await runsParent(["worker-1", "worker-2", "--run-parent"], fixture);
  expect(formatRunsCommand(report)).toContain("worker-1 moved in the list only. Its results still go to Sam.");
  expect(formatRunsCommand(report)).toContain("worker-2 moved. Its notices are off, so Lee won't hear from it.");
});

const scout = { workerId: "agent-w1", workerName: "Scout" };
const current = { ...scout, parentId: "agent-lead", parentName: "Sam" };
it.each([
  ["agent_manager_start_gone", scout, "The agent that started Scout has ended, so Scout can't go back to it. It tells nobody of its results."],
  ["agent_manager_start_gone", current, "The agent that started Scout has ended, so Scout can't go back to it. Its results still go to Sam."],
  ["agent_manager_steer_pending", current, "Couldn't move Scout while Sam was receiving a message. Try again."],
  ["agent_manager_client_link", scout, "Scout reports to an agent on another computer, so it can't move here."],
  ["agent_manager_client_link", { ...scout, host: "Studio" }, "Scout reports to an agent on Studio, so it can't move here."],
  ["agent_manager_steer_pending", scout, "The backend didn't record the move. Try again."],
  ["agent_manager_start_gone", { ...current, workerName: "invalid\nname" }, "The backend didn't record the move. Try again."],
])("explains %s using checked names: %s", async (code, fields, expected) => {
  const fixture = fixtureBackend();
  const details = remoteRefusalDetails(fixture.backend.profile, { code, details: fields });
  fixture.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_remote_error", { details }));
  const { report } = await runsParent(["worker-1", "--run-parent"], fixture);
  expect(report.error.message).toBe(expected);
});
