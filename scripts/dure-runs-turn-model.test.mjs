import { describe, expect, it } from "vitest";
import { formatTurnModel, readTurnModels } from "../cli/lib/agent-turn-model.mjs";
import { collectRunsCommand, formatRunsCommand } from "../cli/lib/runs-command.mjs";

const AT = Date.UTC(2026, 11, 26);
const CAPABILITY = "agent_runtime.turn_model.list.v1";
const entry = (selected, latestTurn, differs = false) => ({ agentId: "agent-1", selected, latestTurn, differs });
const lines = (value) => formatTurnModel(value, AT + 3 * 60_000);

describe("dure runs show names the model of the latest turn (#4181)", () => {
  it("prints it with its effort and age, and warns when the Agent is set to another", () => {
    const ran = { model: "claude-opus-5-6", effort: "high", atMs: AT };
    expect(lines(entry({ model: null, effort: null }, ran))).toEqual([
      "Model: claude-opus-5-6, effort high (latest turn, 3m ago)"]);
    expect(lines(entry({ model: "claude-fable-5-2", effort: null }, ran, true))).toEqual([
      "Model: claude-opus-5-6, effort high (latest turn, 3m ago)",
      "Warning: the Agent is set to claude-fable-5-2, but its latest turn ran on claude-opus-5-6."]);
  });

  it("never passes off what an Agent is set to as what it ran on", () => {
    expect(lines(entry({ model: "opus", effort: "max" }, null))).toEqual([
      "Model: set to opus, effort max; no turn found that says what it ran on"]);
    expect(lines(entry({ model: null, effort: null }, null))).toEqual([
      "Model: its account's default; no turn found that says what it ran on"]);
    expect(lines(undefined)).toEqual([]);
  });

  it("reports it for the Agent that show selects, and shows nothing from an older backend", async () => {
    const run = { operationId: "spawn-1", agentId: "agent-1", name: "worker", providerId: "claude", workspaceId: "w",
      projectId: "p", launchState: "succeeded", createdAtMs: AT, updatedAtMs: AT };
    const answer = entry({ model: "opus", effort: null }, { model: "claude-sonnet-5-6", effort: null, atMs: AT }, true);
    const show = async (capabilities) => {
      const operations = [];
      const report = await collectRunsCommand({ opts: { rest: ["show", "worker"] },
        resolveBackend: async () => ({ profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } } }),
        requestBackend: async (_profile, { operation, body }) => {
          operations.push(operation);
          switch (operation) {
            case "agent_spawn.list": return { result: { schemaVersion: 1, runs: [run], nextCursor: null } };
            case "agent_runtime.projection.inspect":
              return { result: { schemaVersion: 1, state: "unmanaged", agentId: "agent-1" } };
            case "agent_runtime.turn_model.list":
              expect(body).toEqual({ schemaVersion: 1, agents: [{ agentId: "agent-1" }] });
              return { result: { schemaVersion: 1, agents: [answer] } };
            default: throw new Error(`Unexpected operation ${operation}`);
          }
        } });
      expect(report.ok, JSON.stringify(report)).toBe(true);
      return { report, operations, text: formatRunsCommand(report) };
    };
    const current = await show([CAPABILITY]);
    expect(current.report.turnModel).toEqual(answer);
    expect(current.text).toContain("Warning: the Agent is set to opus, but its latest turn ran on claude-sonnet-5-6.");
    const older = await show([]);
    expect(older.report).not.toHaveProperty("turnModel");
    expect(older.operations).not.toContain("agent_runtime.turn_model.list");
    expect(older.text).not.toContain("Model:");
  });

  it("says nothing when the request fails", async () => {
    const backend = { profile: { id: "local", expected: { capabilities: [CAPABILITY] } } };
    expect(await readTurnModels(backend, [{ agentId: "agent-1" }], { requestBackend: async () => { throw new Error("gone"); } })).toBeNull();
  });
});
