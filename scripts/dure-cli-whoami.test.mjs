import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";
import { refusal, runOf } from "./fixtures/send-backend.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const temporaryRoots = [];

afterEach(() => {
  for (const root of temporaryRoots.splice(0)) {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

function fixture() {
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), "dure-whoami-"));
  const root = fs.realpathSync(temporary);
  temporaryRoots.push(root);
  // Not the real path, which on macOS is longer than a backend socket's may be.
  const appRoot = path.join(temporary, "app");
  fs.mkdirSync(appRoot, { recursive: true });
  const agentsPath = path.join(appRoot, "agents.json");
  fs.writeFileSync(
    agentsPath,
    JSON.stringify({
      agents: [
        {
          id: "agent-1",
          name: "codex-1",
          displayName: "Release QA",
          project: "Dure",
          provider: "codex",
          sessionId: "session-1",
          worktree: "/worktrees/codex-1",
          branch: "agent/codex-1",
          kind: "pty",
        },
      ],
    }),
  );
  const [agent] = JSON.parse(fs.readFileSync(agentsPath, "utf8")).agents;
  return {
    agent,
    agentsPath,
    root,
    environment: sessionScrubbedEnvironment({
      HOME: root,
      DURE_HOME: appRoot,
      DURE_APP_CHANNEL: "stable",
      HMUX_SESSION_ID: "session-1",
    }),
  };
}

/** Remove inherited session markers so the fixture owns its identity. */
function sessionScrubbedEnvironment(overrides) {
  const environment = { ...process.env, ...overrides };
  for (const marker of ["HEBBIAN_SESSION", "HEBBIAN_AGENT", "DURE_AGENT_ID"]) {
    delete environment[marker];
  }
  return environment;
}

function run(args, environment, cwd) {
  return spawnSync(process.execPath, [cliPath, ...args], {
    encoding: "utf8",
    env: environment,
    cwd,
  });
}

/** `run` while this process answers as the computer's backend, which records
 * `runs`. */
async function runWithBackend(args, environment, cwd, runs, capabilities = ["agent_spawn.list"]) {
  const { profile, socketPath } = managedLocalCatalog(environment.DURE_HOME, capabilities);
  const { server, requests } = localBackendServer(profile, ({ operation, body }) => {
    if (operation === "client_link.client") throw refusal("client_link_agent_unknown");
    return { schemaVersion: 1, nextCursor: null, runs: runs.filter((entry) => entry.agentId === body.selector) };
  });
  await listen(server, socketPath);
  try {
    const child = spawn(process.execPath, [cliPath, ...args], { env: environment, cwd });
    const result = { stdout: "", stderr: "", requests };
    child.stdout.on("data", (chunk) => { result.stdout += chunk; });
    child.stderr.on("data", (chunk) => { result.stderr += chunk; });
    result.status = await new Promise((resolve, reject) => child.once("error", reject).once("close", resolve));
    return result;
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

function strictFailure(result) {
  expect(result.status).toBe(1);
  return JSON.parse(result.stderr);
}

describe("dure whoami", () => {
  it("names a listed terminal before the backend has adopted its new Session", async () => {
    const { root, environment } = fixture();
    const result = await runWithBackend(["whoami", "--json"], { ...environment, HMUX_WORKSPACE_ID: "workspace-1" },
      root, [], ["client_link.v1"]);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ id: "agent-1", displayName: "Release QA", source: "session" });
    expect(result.requests.map(({ operation }) => operation)).toEqual(["client_link.client"]);
  });

  it("reads the latest display name by stable session identity", () => {
    const { environment } = fixture();
    const result = run(["whoami"], environment);

    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout).toBe("Release QA\n");
  });

  it("keeps canonical resource coordinates in JSON output", () => {
    const { environment } = fixture();
    const result = run(["whoami", "--json"], environment);

    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toEqual({
      id: "agent-1",
      displayName: "Release QA",
      name: "codex-1",
      project: "Dure",
      provider: "codex",
      sessionId: "session-1",
      worktree: "/worktrees/codex-1",
      branch: "agent/codex-1",
      source: "session",
    });
  });

  it.each(["claude", "codex"])("refuses an unregistered %s session despite matching cwd and agent hints", (provider) => {
    const { agent, agentsPath, root, environment } = fixture();
    fs.writeFileSync(agentsPath, JSON.stringify({ agents: [{ ...agent, provider, worktree: root }] }));
    const result = run(["whoami", "--json", "--agent", "codex-1"], {
      ...environment, HMUX_SESSION_ID: "session-unregistered", HEBBIAN_AGENT: "codex-1",
    }, root);
    expect(strictFailure(result).code).toBe("dure_whoami_session_unregistered");
    expect(result.stdout).toBe("");
  });

  it("refuses duplicate automatic session matches", () => {
    const { agent, agentsPath, environment } = fixture();
    fs.writeFileSync(agentsPath, JSON.stringify({ agents: [agent, { ...agent, id: "agent-2" }] }));
    expect(strictFailure(run(["whoami", "--json"], environment)).code)
      .toBe("dure_whoami_session_ambiguous");
  });

  it("refuses conflicting managed and legacy session markers", () => {
    const { environment } = fixture();
    expect(strictFailure(run(["whoami", "--json"], {
      ...environment, HEBBIAN_SESSION: "different-session",
    })).code).toBe("dure_whoami_session_conflict");
  });

  it("refuses multiple agents sharing the nearest worktree", () => {
    const { agent, agentsPath, root, environment } = fixture();
    fs.writeFileSync(agentsPath, JSON.stringify({ agents: [
      { ...agent, worktree: root },
      { ...agent, id: "agent-2", name: "codex-2", sessionId: "session-2", worktree: root },
    ] }));
    delete environment.HMUX_SESSION_ID;
    expect(strictFailure(run(["whoami", "--json"], environment, root)).code)
      .toBe("dure_whoami_worktree_ambiguous");
    const explicit = run(["whoami", "--json", "--agent", "codex-1"], environment, root);
    expect(explicit.status, explicit.stderr).toBe(0);
    expect(JSON.parse(explicit.stdout)).toMatchObject({ id: "agent-1", source: "explicit_agent" });
  });

  it("keeps an unambiguous nearest worktree fallback outside a managed session", () => {
    const { agent, agentsPath, root, environment } = fixture();
    const nested = path.join(root, "nested");
    fs.mkdirSync(nested);
    fs.writeFileSync(agentsPath, JSON.stringify({ agents: [
      { ...agent, worktree: root },
      { ...agent, id: "agent-2", worktree: nested, sessionId: "session-2" },
    ] }));
    delete environment.HMUX_SESSION_ID;
    const result = run(["whoami", "--json"], environment, nested);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ id: "agent-2", source: "worktree" });
  });

  // A Chat agent's tool shell runs in no terminal the agent owns: the backend
  // names its Agent (DURE_AGENT_ID) and HMUX_SESSION_ID, when set, is the
  // runtime's own Session (#2003).
  it.each([
    ["without a Session", {}],
    ["in the runtime's own Session", { HMUX_SESSION_ID: "claude-chat-relay" }],
  ])("names the Agent a Chat agent's tool shell runs for %s", (_, session) => {
    const { agent, agentsPath, root, environment } = fixture();
    fs.writeFileSync(agentsPath, JSON.stringify({ agents: [
      { ...agent, worktree: root },
      { ...agent, id: "agent-chat", name: "lead-remote", displayName: undefined, sessionId: undefined, worktree: root },
    ] }));
    delete environment.HMUX_SESSION_ID;
    const result = run(["whoami", "--json"], { ...environment, ...session, DURE_AGENT_ID: "agent-chat" }, root);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ id: "agent-chat", displayName: "lead-remote", source: "caller_agent" });
  });

  it.each([[[]], [["--agent", "codex-1"]]])(
    "refuses an Agent the app does not list rather than another agent %j", (agentOption) => {
      const { agent, agentsPath, root, environment } = fixture();
      fs.writeFileSync(agentsPath, JSON.stringify({ agents: [{ ...agent, worktree: root }] }));
      delete environment.HMUX_SESSION_ID;
      const result = run(["whoami", "--json", ...agentOption], { ...environment, DURE_AGENT_ID: "agent-headless" }, root);
      expect(strictFailure(result).code).toBe("dure_whoami_caller_agent_unregistered");
    },
  );

  // The app lists an Agent in this very folder, or has no list at all, as on
  // a computer without it; the backend's Run record names the caller (#2023).
  it.each([["lists other Agents", true], ["has no Agent list", false]])(
    "names a Chat Run from its backend's record where the app %s", async (_case, appLists) => {
      const { agent, agentsPath, root, environment } = fixture();
      if (appLists) fs.writeFileSync(agentsPath, JSON.stringify({ agents: [{ ...agent, worktree: root }] }));
      else fs.rmSync(agentsPath);
      const chatRun = { ...environment, HMUX_SESSION_ID: "claude-chat-relay", DURE_AGENT_ID: "agent-headless" };
      const runs = [runOf({ agentId: "agent-headless", name: "release-lead" })];

      const json = await runWithBackend(["whoami", "--json"], chatRun, root, runs);
      expect(json.status, json.stderr).toBe(0);
      expect(JSON.parse(json.stdout)).toEqual({ id: "agent-headless", displayName: "release-lead", name: "release-lead",
        project: null, provider: "claude", sessionId: null, worktree: null, branch: null, source: "caller_agent" });
      expect((await runWithBackend(["whoami"], chatRun, root, runs)).stdout).toBe("release-lead\n");

      const unknown = await runWithBackend(["whoami", "--json"], chatRun, root, []);
      expect(unknown.status).toBe(1);
      expect(unknown.stdout).toBe("");
      expect(strictFailure(unknown).code).toBe("dure_whoami_caller_agent_unregistered");
      expect(unknown.requests.map((request) => request.operation)).toEqual(["agent_spawn.list"]);
    },
  );

  it("says why the backend could not name a caller on a computer without an Agent list", () => {
    const { agentsPath, environment } = fixture();
    fs.rmSync(agentsPath);
    managedLocalCatalog(environment.DURE_HOME, ["agent_spawn.list"]);
    expect(strictFailure(run(["whoami", "--json"], { ...environment, DURE_AGENT_ID: "agent-headless" }))).toMatchObject({
      code: "dure_whoami_caller_agent_unregistered",
      message: expect.stringContaining("This computer's backend could not say either (backend_transport_unavailable).") });
  });

  it.each([["in part", (agents) => JSON.stringify({ agents: [...agents, "not an agent"] }), "could only be read in part"],
    ["not at all", () => "{ not json", "Cannot read the agent registry"]])(
    "fails on an Agent list it can read %s, which may name the caller, rather than answer by its Run", async (_case, written, refusal) => {
      const { agent, agentsPath, root, environment } = fixture();
      fs.writeFileSync(agentsPath, written([agent]));
      const result = await runWithBackend(["whoami", "--json"], { ...environment, DURE_AGENT_ID: "agent-1" }, root,
        [runOf({ agentId: "agent-1", name: "run-name" })]);
      expect(result.status).toBe(1);
      expect(result.stdout).toBe("");
      expect(result.stderr).toContain(refusal);
      expect(result.requests).toEqual([]);
    },
  );

  it.each([["logs", "--help"], ["logs", "-h"], ["help", "logs"]])(
    "shows offline logs help for %j", (...args) => {
      const { root, environment } = fixture();
      fs.rmSync(path.join(root, "app", "agents.json"));
      const result = run(args, environment);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout).toContain("dure logs <name>");
    },
  );

  it("refuses a missing strict session ID before reading the registry", () => {
    const { agentsPath, environment } = fixture();
    const args = ["whoami", "--json", "--strict-session"];
    const invalid = strictFailure(run(args, environment));
    expect(invalid.code).toBe("dure_whoami_strict_session_invalid");
    fs.unlinkSync(agentsPath);
    expect(strictFailure(run(args, environment))).toEqual(invalid);
    expect(run(["whoami", "--strict-session"], environment).stderr).toContain("--strict-session needs a session ID.");
  });

  it("returns one exact local identity in strict session mode", () => {
    const { environment } = fixture();
    const result = run(
      ["whoami", "--json", "--strict-session", "session-1"],
      environment,
    );

    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      id: "agent-1",
      kind: "pty",
      name: "codex-1",
      sessionId: "session-1",
    });
  });

  it("does not fall back to an agent hint when the strict session is missing", () => {
    const { environment } = fixture();
    environment.HEBBIAN_AGENT = "codex-1";
    const result = run(
      ["whoami", "--json", "--strict-session", "session-missing"],
      environment,
    );

    expect(strictFailure(result)).toMatchObject({
      schemaVersion: 1,
      code: "dure_whoami_strict_session_unregistered",
      message: expect.stringContaining("no registry agent owns this session"),
    });
  });

  it("rejects duplicate strict sessions", () => {
    const { agent, agentsPath, environment } = fixture();
    fs.writeFileSync(
      agentsPath,
      JSON.stringify({
        agents: [agent, { ...agent, id: "agent-2", name: "codex-2" }],
      }),
    );

    const result = run(
      ["whoami", "--json", "--strict-session", "session-1"],
      environment,
    );

    expect(strictFailure(result)).toMatchObject({
      schemaVersion: 1,
      code: "dure_whoami_strict_session_ambiguous",
    });
  });

  it("rejects duplicate stable IDs across sessions", () => {
    const { agent, agentsPath, environment } = fixture();
    fs.writeFileSync(
      agentsPath,
      JSON.stringify({
        agents: [
          agent,
          { ...agent, name: "codex-2", sessionId: "session-2" },
        ],
      }),
    );

    const result = run(
      ["whoami", "--json", "--strict-session", "session-1"],
      environment,
    );

    expect(strictFailure(result)).toMatchObject({
      schemaVersion: 1,
      code: "dure_whoami_strict_agent_id_invalid",
      message: expect.stringContaining("unique canonical stable agent ID"),
    });
  });

  it.each(["agent@1", "agent-a.b", "stable-1", "agent-"])(
    "rejects a noncanonical stable ID %s",
    (id) => {
      const { agent, agentsPath, environment } = fixture();
      fs.writeFileSync(
        agentsPath,
        JSON.stringify({ agents: [{ ...agent, id }] }),
      );

      const result = run(
        ["whoami", "--json", "--strict-session", "session-1"],
        environment,
      );

      expect(strictFailure(result)).toMatchObject({
        schemaVersion: 1,
        code: "dure_whoami_strict_agent_id_invalid",
      });
    },
  );

  it("rejects remote SSH identities in strict session mode", () => {
    const { agent, agentsPath, environment } = fixture();
    fs.writeFileSync(
      agentsPath,
      JSON.stringify({ agents: [{ ...agent, kind: "ssh" }] }),
    );

    const result = run(
      ["whoami", "--json", "--strict-session", "session-1"],
      environment,
    );

    expect(strictFailure(result)).toMatchObject({
      schemaVersion: 1,
      code: "dure_whoami_strict_transport_unsupported",
      message: expect.stringContaining("local pty agent identity"),
    });
  });

  it("provides English help that explains rename semantics", () => {
    const result = run(["whoami", "--help"], { ...process.env });

    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout).toContain("latest IDE identity");
    expect(result.stdout).toContain("does not move the worktree");
    expect(result.stdout).toContain("HMUX_SESSION_NAME remains the launch-time");
    expect(result.stdout).toContain("--strict-session ID");
  });
});
