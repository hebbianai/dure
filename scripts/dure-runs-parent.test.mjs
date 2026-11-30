import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { parseRunsOptions } from "../cli/lib/runs-command.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const CAPABILITY = "agents.manager_choice_v1";
const temporaryRoots = [];
const servers = [];

afterEach(async () => {
  await Promise.all(servers.splice(0).map((server) => new Promise((resolve) => server.close(resolve))));
  for (const root of temporaryRoots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function runCli(args, environment) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [cliPath, ...args], { env: environment, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });
}

const agent = (id, name, project = "catchtype") =>
  ({ id, name, displayName: name, project, sessionId: `session-${id}`, provider: "claude" });
const AGENTS = [
  agent("agent-lead", "batch-lead"),
  agent("agent-w1", "worker-1"),
  agent("agent-w2", "worker-2"),
  agent("agent-twin-a", "twin"),
  agent("agent-twin-b", "twin"),
];

/** A connected app answering the manager choice route the way the app does:
 * each agent's display manager after the change. */
async function fixtureApp({ capabilities = [CAPABILITY], answer } = {}) {
  const requests = [];
  const server = createServer((incoming, response) => {
    let body = "";
    incoming.setEncoding("utf8");
    incoming.on("data", (chunk) => { body += chunk; });
    incoming.on("end", () => {
      const request = { url: incoming.url, body: JSON.parse(body || "null") };
      requests.push(request);
      const { agentIds, managerChoice } = request.body;
      const result = answer?.(request) ?? { status: 200, body: { ok: true, managerChoice: {
        schemaVersion: 1, managerChoice, persisted: true,
        agents: agentIds.map((agentId) => ({ agentId, manager: managerChoice.agentId ?? null, changed: true })),
      } } };
      response.writeHead(result.status, { "Content-Type": "application/json" });
      response.end(JSON.stringify(result.body));
    });
  });
  servers.push(server);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const home = mkdtempSync(join(tmpdir(), "dure-runs-parent-"));
  temporaryRoots.push(home);
  const dureHome = join(home, ".dure");
  mkdirSync(dureHome, { recursive: true });
  writeFileSync(join(dureHome, "server.json"), JSON.stringify({
    schemaVersion: 1, apiVersion: 1, packageVersion: "0.1.4", buildId: "0.1.4+fixture",
    port: server.address().port, token: "client-control-token", channel: "stable",
    generation: "client-generation-1", capabilities, processId: 42,
  }));
  writeFileSync(join(dureHome, "agents.json"), JSON.stringify({ updatedAt: 1, agents: AGENTS }));
  const environment = { ...process.env, HOME: home, DURE_HOME: dureHome, HMUX_DISCOVERY_ROOT: join(home, "hmux-discovery") };
  for (const name of ["DURE_APP_CHANNEL", "HEBBIAN_APP_CHANNEL", "DURE_BACKEND_PROFILE", "HMUX_SESSION_ID",
    "HMUX_WORKSPACE_ID", "DURE_AGENT_ID"]) delete environment[name];
  return { environment, requests };
}

describe("dure runs parent", () => {
  it("puts agents named as dure run --parent names them under the parent, through the app", async () => {
    const app = await fixtureApp();
    const result = await runCli(["runs", "parent", "worker-1", "catchtype/worker-2", "session-agent-w1",
      "--parent", "batch-lead", "--json"], app.environment);
    expect(result.code, result.stderr).toBe(0);
    expect(app.requests).toEqual([{ url: "/agents/manager-choice", body: {
      schemaVersion: 1, agentIds: ["agent-w1", "agent-w2"], managerChoice: { agentId: "agent-lead" },
    } }]);
    expect(JSON.parse(result.stdout)).toEqual({
      schemaVersion: 1, apiVersion: "dure.runs/v1", action: "parent", ok: true,
      parent: { agentId: "agent-lead", name: "batch-lead" },
      agents: [
        { agentId: "agent-w1", name: "worker-1", changed: true, manager: { agentId: "agent-lead", name: "batch-lead" } },
        { agentId: "agent-w2", name: "worker-2", changed: true, manager: { agentId: "agent-lead", name: "batch-lead" } },
      ],
    });
  });

  it("puts an agent at the top level with --no-parent, and says the Run keeps its parent", async () => {
    const app = await fixtureApp();
    const result = await runCli(["runs", "parent", "agent-w1", "--no-parent"], app.environment);
    expect(result.code, result.stderr).toBe(0);
    expect(app.requests[0].body).toEqual({ schemaVersion: 1, agentIds: ["agent-w1"], managerChoice: { topLevel: true } });
    expect(result.stdout).toBe("worker-1: now at the top level\nThis is where the app shows them. Each Run keeps " +
      "the parent it was started with, which dure wait --children and child results follow.\n");
  });

  it("passes the app's refusal on, and checks its receipt", async () => {
    const refusing = await fixtureApp({ answer: () => ({ status: 409, body: { ok: false, error: {
      code: "manager_below", message: "The manager is below an agent being moved." } } }) });
    const refused = await runCli(["runs", "parent", "batch-lead", "--parent", "worker-1", "--json"], refusing.environment);
    expect(refused.code).toBe(2);
    expect(JSON.parse(refused.stdout)).toMatchObject({ ok: false, error: { code: "manager_below" } });

    const garbled = await fixtureApp({ answer: () => ({ status: 200, body: { ok: true, managerChoice: {
      schemaVersion: 1, managerChoice: { topLevel: true }, persisted: true, agents: [] } } }) });
    const unconfirmed = await runCli(["runs", "parent", "worker-1", "--no-parent", "--json"], garbled.environment);
    expect(JSON.parse(unconfirmed.stdout)).toMatchObject({ ok: false, error: { code: "client_response_invalid" } });
  });

  it("asks the app nothing when a side is not exactly one Agent, or the app predates the route", async () => {
    const app = await fixtureApp();
    const missing = await runCli(["runs", "parent", "worker-9", "--parent", "batch-lead", "--json"], app.environment);
    expect(JSON.parse(missing.stdout)).toMatchObject({ ok: false, error: { code: "agent_not_found" } });
    const ambiguous = await runCli(["runs", "parent", "worker-1", "--parent", "twin", "--json"], app.environment);
    expect(JSON.parse(ambiguous.stdout)).toMatchObject({ ok: false, error: { code: "run_parent_ambiguous",
      message: "2 Agents match twin. Use an Agent ID." } });
    expect(app.requests).toEqual([]);

    const older = await fixtureApp({ capabilities: [] });
    const outdated = await runCli(["runs", "parent", "worker-1", "--no-parent", "--json"], older.environment);
    expect(JSON.parse(outdated.stdout)).toMatchObject({ ok: false, error: { code: "client_capability_missing" } });
    expect(older.requests).toEqual([]);
  });

  it("takes exactly one of --parent and --no-parent, and no other action takes them", () => {
    expect(parseRunsOptions(["parent", "w1", "w2", "--parent", "lead", "--json"]))
      .toMatchObject({ rest: ["parent", "w1", "w2"], parent: "lead", json: true });
    expect(parseRunsOptions(["parent", "w1", "--no-parent"])).toMatchObject({ noParent: true });
    for (const args of [["parent", "w1", "--parent", "lead", "--backend", "local"],
      ["parent", "w1", "--no-parent", "--project", "dure"], ["show", "w1", "--parent", "lead"],
      ["notify", "w1", "--no-parent"]]) {
      expect(() => parseRunsOptions(args), args.join(" ")).toThrow(expect.objectContaining({ code: "runs_request_invalid" }));
    }
  });

  it.each([
    [["runs", "parent", "worker-1"]],
    [["runs", "parent", "worker-1", "--parent", "batch-lead", "--no-parent"]],
    [["runs", "parent", "--parent", "batch-lead"]],
    [["runs", "parent", "worker-1", "--parent", ""]],
  ])("refuses %j without asking the app", async (args) => {
    const app = await fixtureApp();
    const result = await runCli([...args, "--json"], app.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { code: "runs_request_invalid" } });
    expect(app.requests).toEqual([]);
  });
});
