import { describe, expect, it, vi } from "vitest";
import {
  collectBackendAgentTranscript,
  formatBackendAgentTranscript,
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
