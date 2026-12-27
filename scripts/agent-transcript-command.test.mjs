import { describe, expect, it, vi } from "vitest";
import {
  collectBackendAgentTranscript,
  formatBackendAgentTranscript,
  listedTranscriptAgent,
} from "../cli/lib/agent-transcript-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { runOf, sendBackend } from "./fixtures/send-backend.mjs";

const profile = {
  id: "local",
  transport: { kind: "local" },
  expected: {
    backendId: "backend-1",
    generation: "generation-1",
    protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
    capabilities: [
      "agent_conversation.inspect",
      "agent_conversation.read.v7",
    ],
  },
  deadlineMs: 2_500,
};

const binding = {
  schemaVersion: 1,
  interactionSessionId: "interaction-1",
  agentId: "agent-1",
  providerId: "codex",
  executionProfile: { kind: "provider_default" },
  providerConversationRef: "thread-1",
  runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" },
  timelineEpoch: "timeline-1",
  bindingRevision: 1,
  historyComplete: true,
  createdAtMs: 1,
  updatedAtMs: 1,
};

describe("agent transcript CLI adapter", () => {
  it("uses inspect and canonical timeline read on the selected backend", async () => {
    const requestBackend = vi
      .fn()
      .mockResolvedValueOnce({ result: { schemaVersion: 1, binding } })
      .mockResolvedValueOnce({
        result: {
          schemaVersion: 1,
          read: {
            type: "page",
            page: {
              binding,
              rows: [
                {
                  cursor: { epoch: "timeline-1", sequence: 1 },
                  item: {
                    itemId: "item-1",
                    turnId: null,
                    clientMessageId: null,
                    providerMessageId: null,
                    body: { type: "message", role: "user", markdown: "ship it" },
                    createdAtMs: 1,
                  },
                },
              ],
              liveText: [],
              pendingRequests: [],
              activeTurn: null, latestFailure: null,
              finalCursor: { epoch: "timeline-1", sequence: 1 },
              hasMore: false,
            },
          },
        },
      });

    const transcript = await collectBackendAgentTranscript({
      agentId: "agent-1",
      backend: { profile, transportOptions: {} },
      entryLimit: 20,
      expectedInteractionSessionId: "interaction-1",
      requestBackend,
    });

    expect(requestBackend.mock.calls.map((call) => call[1].operation)).toEqual([
      "agent_conversation.inspect",
      "agent_conversation.read",
    ]);
    expect(requestBackend.mock.calls[1][1].requiredCapabilities).toEqual([
      "agent_conversation.read.v7",
    ]);
    expect(formatBackendAgentTranscript(transcript)).toContain("## User\n\nship it");
    expect(JSON.parse(formatBackendAgentTranscript(transcript, { json: true }))).toMatchObject({
      kind: "dure.agent_transcript",
      scope: { kind: "last", count: 20 },
    });
  });

  it("refuses a Run name two Runs share with each exact transcript command", async () => {
    const run = {
      agentId: "agent-work-3",
      operationId: "spawn-work-3",
      name: "work-3",
      providerId: "claude",
      workspaceId: "workspace-1",
      projectId: "project-1",
      launchState: "succeeded",
      createdAtMs: 1,
      updatedAtMs: 1,
    };
    const other = { ...run, agentId: "agent-work-3b", operationId: "spawn-work-3b", projectId: "project-2" };
    // A backend that predates project names: the candidates keep their IDs.
    const requestBackend = vi.fn().mockResolvedValueOnce({
      result: { schemaVersion: 1, runs: [run, other], nextCursor: null },
    }).mockRejectedValueOnce(new BackendTransportError("backend_transport_capability_missing"));

    const transcript = collectBackendAgentTranscript({
      selector: "work-3",
      registry: { state: "absent", agents: [] },
      backend: { profile, transportOptions: {} },
      entryLimit: 20,
      requestBackend,
    });

    await expect(transcript).rejects.toMatchObject({ code: "run_selector_ambiguous" });
    const { message } = await transcript.catch((error) => error);
    expect(message).toContain("dure transcript agent-work-3 --backend local");
    expect(message).toContain("dure transcript agent-work-3b --backend local");
    expect(requestBackend.mock.calls.map((call) => call[1].operation)).toEqual(["agent_spawn.list", "projects.list"]);
  });

  it("names each candidate by project/name within the --workspace it was asked about", async () => {
    // Workspace w1 holds worker in project qa ("checks") and one moved to web
    // ("site"); w2 holds another worker in qa.
    const terminal = (name, projectId, workspaceId) => ({ interactionProfile: "native_cli", projectId,
      sessionId: `session-${name}`, workspaceId });
    const f = sendBackend({
      agents: { "agent-a": terminal("a", "qa", "w1"), "agent-b": terminal("b", "web", "w1"),
        "agent-c": terminal("c", "qa", "w2") },
      runs: ["a", "b"].map((id) => runOf({ agentId: `agent-${id}`, name: "worker", projectId: "qa", workspaceId: "w1" }))
        .concat(runOf({ agentId: "agent-c", name: "worker", projectId: "qa", workspaceId: "w2" })),
      projects: { qa: "checks", web: "site" },
    });
    const select = (selector) => collectBackendAgentTranscript({ selector, workspaceId: "w1",
      registry: { state: "absent", agents: [] }, backend: f.backend, entryLimit: 20, requestBackend: f.requestBackend });
    const { message } = await select("worker").catch((error) => error);
    expect(message).toContain("    dure transcript checks/worker --workspace w1 --backend local\n");
    expect(message).toContain("    dure transcript site/worker --workspace w1 --backend local");
    // The command it printed selects that one Agent in w1, though w2 also has a checks/worker.
    await select("checks/worker").catch(() => {});
    expect(f.requests.filter((request) => request.operation === "agent_conversation.inspect").map((request) =>
      request.body.agentId)).toEqual(["agent-a"]);
  });

  it("never says a project/name has no Run while Runs with that name are left unread", async () => {
    // 64 Runs named worker fill the first page, two of them in w1; more follow.
    const older = Array.from({ length: 64 }, (_, i) => runOf({ agentId: `agent-old-${String(i).padStart(2, "0")}`,
      name: "worker", projectId: "qa", workspaceId: i < 2 ? "w1" : "w9" }));
    const f = sendBackend({ projects: { qa: "checks", web: "site" },
      answers: { "agent_spawn.list": { schemaVersion: 1, runs: older, nextCursor: older.at(-1).operationId } } });
    const refused = await collectBackendAgentTranscript({ selector: "site/worker", workspaceId: "w1",
      registry: { state: "absent", agents: [] }, backend: f.backend, entryLimit: 20, requestBackend: f.requestBackend })
      .catch((error) => error);
    expect(refused).toMatchObject({ code: "run_selector_ambiguous" });
    expect(refused.message.split("\n")[0])
      .toBe("More than 2 Runs are named worker, too many to read which are in project site now. Retry with one of them:");
  });

  it("says that a Run without a conversation has not launched, and where to see why (#3896)", async () => {
    const refusal = (launchState) => {
      const run = runOf({ agentId: "agent-1", name: "worker", launchState });
      const f = sendBackend({ answers: { "agent_spawn.list": { schemaVersion: 1, runs: [run], nextCursor: null },
        "agent_conversation.inspect": { schemaVersion: 1, binding: null } } });
      return collectBackendAgentTranscript({ selector: "worker", registry: { state: "absent", agents: [] },
        backend: f.backend, entryLimit: 20, requestBackend: f.requestBackend }).catch(({ message }) => message);
    };
    const none = "This Agent has no structured conversation transcript.";
    expect(await refusal("retry_required")).toBe(`${none} Its launch has not succeeded (retry_required): see why with ` +
      "dure runs show agent-1 --backend local.");
    expect(await refusal("succeeded")).toBe(none);
  });

  it("refuses a Run in another workspace than --workspace names", async () => {
    const requestBackend = vi.fn().mockResolvedValueOnce({
      result: {
        schemaVersion: 1,
        nextCursor: null,
        runs: [{
          agentId: "agent-1",
          operationId: "spawn-1",
          name: "work-3",
          providerId: "codex",
          workspaceId: "workspace-1",
          projectId: "project-1",
          launchState: "succeeded",
          createdAtMs: 1,
          updatedAtMs: 1,
        }],
      },
    });

    await expect(collectBackendAgentTranscript({
      selector: "work-3",
      registry: { state: "absent", agents: [] },
      workspaceId: "workspace-2",
      backend: { profile, transportOptions: {} },
      entryLimit: 20,
      requestBackend,
    })).rejects.toThrow("No Agent work-3 on backend local is in workspace workspace-2.");
    expect(requestBackend).toHaveBeenCalledTimes(1);
  });

  it("reads the Run in --workspace when Runs in other workspaces share its name", async () => {
    const run = {
      agentId: "agent-1",
      operationId: "spawn-1",
      name: "work-3",
      providerId: "codex",
      workspaceId: "workspace-1",
      projectId: "project-1",
      launchState: "succeeded",
      createdAtMs: 1,
      updatedAtMs: 1,
    };
    const other = { ...run, agentId: "agent-2", operationId: "spawn-2", workspaceId: "workspace-2" };
    const requestBackend = vi
      .fn()
      .mockResolvedValueOnce({ result: { schemaVersion: 1, runs: [run, other], nextCursor: null } })
      .mockResolvedValueOnce({ result: { schemaVersion: 1, binding: { ...binding, agentId: "agent-2" } } })
      .mockResolvedValueOnce({
        result: {
          schemaVersion: 1,
          read: {
            type: "page",
            page: {
              binding: { ...binding, agentId: "agent-2" },
              rows: [],
              liveText: [],
              pendingRequests: [],
              activeTurn: null, latestFailure: null,
              finalCursor: { epoch: "timeline-1", sequence: 0 },
              hasMore: false,
            },
          },
        },
      });

    const transcript = await collectBackendAgentTranscript({
      selector: "work-3",
      registry: { state: "absent", agents: [] },
      workspaceId: "workspace-2",
      backend: { profile, transportOptions: {} },
      entryLimit: 20,
      requestBackend,
    });

    expect(transcript.binding.agentId).toBe("agent-2");
    expect(requestBackend.mock.calls[1][1].body).toEqual({ schemaVersion: 1, agentId: "agent-2" });
  });
});

// --workspace takes the beginning of a workspace ID, as the refusals here
// show it, and one that fits several Agents' workspaces selects none (#2924).
describe("transcript --workspace by the beginning of a workspace ID", () => {
  const part = (head) => head.padEnd(32, "0");
  const listedAgent = (head, workspace) => ({ id: `agent-${part(head)}`, name: "worker", project: "qa",
    sessionId: `session-${part(head)}`, runtimeBinding: { source: "local", workspaceId: `workspace-${part(workspace)}` } });

  it("selects the Agent of the app's list in the one workspace it fits, and names the others by 8 characters", () => {
    const registry = { agents: [listedAgent("aaaaaaaa", "5e5e5e01"), listedAgent("bbbbbbbb", "7a7a7a01")] };
    expect(listedTranscriptAgent(registry, "worker", { workspaceId: "5e5e5e" }).agent?.id).toBe(`agent-${part("aaaaaaaa")}`);
    expect(listedTranscriptAgent(registry, "worker", { workspaceId: "workspace-7a7a7a" }).agent?.id)
      .toBe(`agent-${part("bbbbbbbb")}`);
    expect(listedTranscriptAgent(registry, "worker", { workspaceId: "c0ffee" }).error.split("\n")).toEqual([
      "No agent 'worker' found in workspace 'c0ffee'.",
      "Found 2 agent(s) with that name in other workspaces:",
      "  qa/worker (aaaaaaaa workspace=5e5e5e01)",
      "  qa/worker (bbbbbbbb workspace=7a7a7a01)",
    ]);
  });

  it("selects none of the Agents of two workspaces it fits, naming each by the characters that tell them apart", () => {
    const registry = { agents: [listedAgent("aaaaaaaa", "5e5e5e01"), listedAgent("bbbbbbbb", "5e5e5e02")] };
    expect(listedTranscriptAgent(registry, "worker", { workspaceId: "5e5e5e" }).error.split("\n")).toEqual([
      "'worker' matches multiple Agents; use project/name, an Agent ID, or --workspace ID:",
      "  qa/worker (aaaaaaaa workspace=5e5e5e01)",
      "  qa/worker (bbbbbbbb workspace=5e5e5e02)",
    ]);
    // --json keeps whole IDs in the refusal it prints as text.
    expect(listedTranscriptAgent(registry, "worker", { workspaceId: "5e5e5e", short: false }).error.split("\n").slice(1))
      .toEqual([`  qa/worker (agent-${part("aaaaaaaa")} workspace=workspace-${part("5e5e5e01")})`,
        `  qa/worker (agent-${part("bbbbbbbb")} workspace=workspace-${part("5e5e5e02")})`]);
    // Each name it prints selects that Agent alone.
    expect(listedTranscriptAgent(registry, "aaaaaaaa", {}).agent?.id).toBe(`agent-${part("aaaaaaaa")}`);
    expect(listedTranscriptAgent(registry, "worker", { workspaceId: "5e5e5e02" }).agent?.id)
      .toBe(`agent-${part("bbbbbbbb")}`);
  });

  it("selects none of the backend's Runs in two workspaces it fits, retried by 8 characters", async () => {
    const run = (head, workspace) => runOf({ agentId: `agent-${part(head)}`, operationId: `spawn-${part(head)}`,
      name: "worker", workspaceId: `workspace-${part(workspace)}` });
    const f = sendBackend({ runs: [run("aaaaaaaa", "5e5e5e01"), run("bbbbbbbb", "5e5e5e02")] });
    const refused = await collectBackendAgentTranscript({ selector: "worker", workspaceId: "5e5e5e",
      registry: { state: "absent", agents: [] }, backend: f.backend, entryLimit: 20, requestBackend: f.requestBackend })
      .catch((error) => error);
    expect(refused.code).toBe("run_selector_ambiguous");
    expect(refused.message.split("\n")).toEqual([
      "2 Runs match worker in workspaces that begin with 5e5e5e. Retry with one of them:",
      "  worker\tqa\tsucceeded", "    dure transcript aaaaaaaa --workspace 5e5e5e --backend local",
      "  worker\tqa\tsucceeded", "    dure transcript bbbbbbbb --workspace 5e5e5e --backend local",
    ]);
    expect(f.requests.some((request) => request.operation === "agent_conversation.inspect")).toBe(false);
    const whole = await collectBackendAgentTranscript({ selector: "worker", workspaceId: "5e5e5e", short: false,
      registry: { state: "absent", agents: [] }, backend: f.backend, entryLimit: 20, requestBackend: f.requestBackend })
      .catch((error) => error);
    expect(whole.message).toContain(`    dure transcript agent-${part("aaaaaaaa")} --workspace 5e5e5e --backend local\n`);
    // The command it printed reads that one Agent.
    await collectBackendAgentTranscript({ selector: "bbbbbbbb", workspaceId: "5e5e5e",
      registry: { state: "absent", agents: [] }, backend: f.backend, entryLimit: 20, requestBackend: f.requestBackend })
      .catch(() => {});
    expect(f.requests.filter((request) => request.operation === "agent_conversation.inspect")
      .map((request) => request.body.agentId)).toEqual([`agent-${part("bbbbbbbb")}`]);
  });
});
