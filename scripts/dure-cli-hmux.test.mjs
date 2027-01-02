import { spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { formatDureSendHeader } from "../cli/lib/contracts/dure-send-header.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const temporaryRoots = [];
const servers = [];

afterEach(async () => {
  await Promise.all(
    servers.splice(0).map(
      (server) =>
        new Promise((resolve) => {
          server.close(resolve);
        }),
    ),
  );
  for (const root of temporaryRoots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

function runCli(args, environment) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [cliPath, ...args], {
      env: environment,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });
}

function isolatedEnvironment(overrides = {}) {
  const environment = { ...process.env };
  delete environment.DURE_APP_CHANNEL;
  delete environment.DURE_HOME;
  delete environment.DURE_HMUX_BIN;
  delete environment.HEBBIAN_APP_CHANNEL;
  delete environment.HEBBIAN_HMUX_BIN;
  // The dure send header names the Session the CLI runs in; these fixtures run outside one.
  delete environment.HMUX_SESSION_ID;
  delete environment.HMUX_WORKSPACE_ID;
  return { ...environment, ...overrides };
}

const SEND_HEADER = `${formatDureSendHeader()} `;

// Like isolatedEnvironment, but with the color toggles removed so the CLI
// renders its plain human-readable output.
function colorCapableEnvironment(overrides = {}) {
  const environment = isolatedEnvironment(overrides);
  delete environment.NO_COLOR;
  delete environment.FORCE_COLOR;
  return environment;
}

// Starts a disposable app-server fixture (closed by afterEach) and returns
// the TCP port it listens on.
async function startAppServer(handle) {
  const server = createServer(handle);
  servers.push(server);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") {
    throw new Error("test server has no TCP port");
  }
  return address.port;
}

// Wraps a request handler so it runs with the fully accumulated UTF-8 body.
function withBody(handle) {
  return (incoming, response) => {
    let body = "";
    incoming.setEncoding("utf8");
    incoming.on("data", (chunk) => {
      body += chunk;
    });
    incoming.on("end", () => handle(incoming, response, body));
  };
}

function respondJson(response, payload, status = 200) {
  response.writeHead(status, { "Content-Type": "application/json" });
  response.end(JSON.stringify(payload));
}

// The method/url/authorization identity of a broker request.
function requestIdentity(incoming) {
  return {
    method: incoming.method,
    url: incoming.url,
    authorization: incoming.headers.authorization,
  };
}

// Creates an isolated HOME with a ~/.dure directory, registered for cleanup.
function isolatedHome(prefix) {
  const home = mkdtempSync(join(tmpdir(), prefix));
  temporaryRoots.push(home);
  const dureDir = join(home, ".dure");
  mkdirSync(dureDir, { recursive: true });
  return { home, dureDir };
}

function writeServerConfig(directory, port, token, capabilities) {
  writeFileSync(
    join(directory, "server.json"),
    JSON.stringify({
      port,
      token,
      ...(capabilities ? { capabilities } : {}),
    }),
  );
}

// Isolated HOME whose ~/.dure/server.json points at the fixture server.
function homeWithServer(prefix, port, token, capabilities) {
  const { home, dureDir } = isolatedHome(prefix);
  writeServerConfig(dureDir, port, token, capabilities);
  return { home, dureDir };
}

// DURE_HOME pointing at the fixture app (none without `appPort`, like a
// headless host) plus an SSH backend profile whose `ssh` is a fake backend
// holding one scheduled Run record and its stop journal. With
// DURE_FAKE_BACKEND_STALE_PLAN=1 the journal starts with a saved plan that
// names an earlier runtime generation, which apply refuses as stale. Each
// backend request is logged as one JSON line.
function scheduledRunBackendFixture(appPort, { extraCapabilities = [] } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-stop-run-record-"));
  temporaryRoots.push(root);
  if (appPort !== undefined) writeServerConfig(root, appPort, "stop-token");
  const capabilities = ["agent_spawn.list", "dispatch.stop.apply", "dispatch.stop.preview", "dispatch.stop.status",
    "schedule.occurrences", "schedule.runtime_observation_v1", ...extraCapabilities];
  writeFileSync(join(root, "backend-profiles.json"), JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_profiles", profiles: [{
      id: "remote-a", default: true,
      transport: { kind: "ssh", host: "remote-a.example.test", port: 22, user: "dure",
        endpoint: { kind: "tcp", host: "127.0.0.1", port: 6767 }, batchMode: true,
        strictHostKeyChecking: "yes", connectTimeoutMs: 1_000 },
      auth: { kind: "identity_file", reference: "credential-profile:remote-a" },
      trust: { kind: "known_hosts", reference: "known-hosts-profile:remote-a" },
      expected: { backendId: "remote-a-backend", generation: "remote-a-generation-1",
        protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
        capabilities },
      deadlineMs: 10_000,
    }],
  }), { mode: 0o600 });
  const identity = join(root, "remote-a-identity");
  const knownHosts = join(root, "remote-a-known-hosts");
  writeFileSync(identity, "private material", { mode: 0o600 });
  writeFileSync(knownHosts, "remote-a.example.test fixture", { mode: 0o600 });
  writeFileSync(join(root, "backend-ssh-references.json"), JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_ssh_references", references: [
      { reference: "credential-profile:remote-a", kind: "identity_file", path: identity },
      { reference: "known-hosts-profile:remote-a", kind: "known_hosts_file", path: knownHosts },
    ],
  }), { mode: 0o600 });
  const bin = join(root, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "ssh"), `#!/usr/bin/env node
const { appendFileSync, readFileSync } = require("node:fs");
const request = JSON.parse(readFileSync(0, "utf8"));
appendFileSync(process.env.DURE_FAKE_BACKEND_LOG, JSON.stringify({ operation: request.operation, body: request.body }) + "\\n");
const run = { agentId: "agent-scheduled-1", operationId: "spawn-scheduled-1", name: "nightly-review",
  providerId: "codex", workspaceId: "workspace-1", projectId: "dure", launchState: "succeeded",
  createdAtMs: 1700000000000, updatedAtMs: 1700000000000 };
const stop = (state, journalRevision, operationId = "dispatch-stop-1") => ({ schemaVersion: 1, receipt: {
  plan: { schemaVersion: 1, operationId, agentId: run.agentId,
    planToken: "sha256:" + (operationId === "dispatch-stop-1" ? "a" : "0").repeat(64), workspaceDisposition: "preserve",
    spawn: { operationId: run.operationId } },
  state, journalRevision, createdAtMs: 1700000000000, updatedAtMs: 1700000000000 } });
const stalePlan = process.env.DURE_FAKE_BACKEND_STALE_PLAN === "1";
const selector = request.body.selector;
const session = { sessionId: "session-1", workspaceId: "workspace-1", providerId: "codex", runnerPrincipal: "local-user",
  runnerInstance: "runner-1", channelEpoch: "1", hostInstanceId: "host-1", terminalEpoch: "terminal-1" };
// The idle Run is the one the Run record names; another Run of the schedule is working.
const occurrence = (key, operationId, activity, attention) => ({ schemaVersion: 2, scheduleId: "nightly",
  scheduleRevision: 1, trigger: { kind: "scheduled", scheduledForMs: 1700000040000 }, idempotencyKey: key,
  launchState: "started", operationId, runtime: { state: "observed", observedAtMs: 1700000050000, session,
    lifecycle: "running", activity, attention }, createdAtMs: 1700000040000, updatedAtMs: 1700000040000 });
const result = {
  "schedule.occurrences": () => ({ schemaVersion: 1, occurrences: [
    occurrence("nightly-stuck", run.operationId, "waiting", "input_required"),
    occurrence("nightly-working", "spawn-scheduled-2", "working", "none"),
  ] }),
  "agent_spawn.list": () => ({ schemaVersion: 1, nextCursor: null,
    runs: [run.agentId, run.operationId, run.name].includes(selector) ? [run] : [] }),
  "dispatch.stop.status": () => stalePlan ? stop({ status: "planned" }, 1, "dispatch-stop-0")
    : { schemaVersion: 1, receipt: null },
  "dispatch.stop.preview": () => stop({ status: "planned" }, 1),
  "dispatch.stop.apply": () => request.body.operationId === "dispatch-stop-0" ? undefined
    : stop({ status: "workspace_preserved", runtime: {} }, 3),
  "agent_runtime.projection.inspect": () => ({ schemaVersion: 1, agentId: request.body.agentId, state: "unmanaged" }),
  "agent_runtime.stop": () => ({ schemaVersion: 1, stopped: true }),
}[request.operation]();
const backend = { id: request.expected.backendId, generation: request.expected.generation,
  protocol: { major: 1, minor: 0 }, capabilities: ${JSON.stringify(capabilities)}, observedAtMs: Date.now() };
process.stdout.write(JSON.stringify(result === undefined
  ? { schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.error",
    requestId: request.requestId, backend, error: { code: "agent_dispatch_stop_conflict",
      message: "agent_dispatch_stop_conflict", details: { disposition: "stale_generation" } } }
  : { schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
    requestId: request.requestId, backend, result }));
`);
  chmodSync(join(bin, "ssh"), 0o755);
  return { root, bin, log: join(root, "backend-requests.jsonl") };
}

// Registry with one managed agent bound to an exact local Hmux runtime.
function writeManagedAgentRegistry(directory, agentOverrides = {}) {
  writeFileSync(
    join(directory, "agents.json"),
    JSON.stringify({
      agents: [
        {
          id: "agent-1",
          name: "hebbian-frontend",
          project: "HebbianIDE",
          provider: "codex",
          sessionId: "managed-session-1",
          runtimeBinding: {
            runtime: "hmux_managed_v1",
            source: "local",
            hostId: "local",
            sessionId: "managed-session-1",
            workspaceId: "workspace-1",
          },
          ...agentOverrides,
        },
      ],
    }),
  );
}

describe("Dure Hmux IDE CLI", () => {
  it.each([
    [
      "canonical Dure input",
      {
        DURE_APP_CHANNEL: "dev-feature-a1b2c3d4",
        HEBBIAN_APP_CHANNEL: "dev-legacy-decoy-a1b2c3d4",
      },
    ],
    [
      "legacy fallback",
      { HEBBIAN_APP_CHANNEL: "dev-feature-a1b2c3d4" },
    ],
  ])(
    "routes a development channel through %s",
    async (_label, channelEnvironment) => {
      let request;
      const port = await startAppServer((incoming, response) => {
        request = requestIdentity(incoming);
        respondJson(response, {
          ok: true,
          pane: {
            desktopId: "desktop-dev",
            panelId: "term:dev",
            sessionId: "session-dev",
            workspaceId: "workspace-dev",
          },
        });
      });

      const { home, dureDir } = isolatedHome("dure-cli-channel-");
      const channelDir = join(dureDir, "channels", "dev-feature-a1b2c3d4");
      mkdirSync(channelDir, { recursive: true });
      writeServerConfig(dureDir, 1, "stable-decoy");
      writeServerConfig(channelDir, port, "dev-token");

      const result = await runCli(
        ["hmux", "attach", "--name", "dev-session"],
        isolatedEnvironment({
          HOME: home,
          ...channelEnvironment,
        }),
      );

      expect(result).toMatchObject({ code: 0, stderr: "" });
      expect(result.stdout).toContain("desktop-dev/term:dev");
      expect(request).toEqual({
        method: "POST",
        url: "/hmux/attach",
        authorization: "Bearer dev-token",
      });
    },
  );

  it("attaches by exact name without reading the agent registry", async () => {
    let request;
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { ...requestIdentity(incoming), body: JSON.parse(body) };
        respondJson(response, {
          ok: true,
          pane: {
            desktopId: "desktop-1",
            panelId: "term:standalone-1",
            sessionId: "standalone-1",
            workspaceId: "workspace-1",
          },
        });
      }),
    );

    const { home } = homeWithServer("hebbian-cli-hmux-", port, "test-token");
    const result = await runCli(
      ["hmux", "attach", "--name", "hmux-spawn-reliability"],
      colorCapableEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain(
      "hmux-spawn-reliability → desktop-1/term:standalone-1",
    );
    expect(request).toEqual({
      method: "POST",
      url: "/hmux/attach",
      authorization: "Bearer test-token",
      body: { name: "hmux-spawn-reliability" },
    });
  });

  it("targets a canonical Space while sending an equal legacy alias", async () => {
    const requests = [];
    const port = await startAppServer(
      withBody((_incoming, response, body) => {
        requests.push(JSON.parse(body));
        respondJson(response, {
          ok: true,
          pane: {
            spaceId: "space-a",
            desktopId: "space-a",
            panelId: "term:standalone-a",
            sessionId: "standalone-a",
            workspaceId: "workspace-a",
          },
        });
      }),
    );

    const { home } = homeWithServer("dure-cli-hmux-space-", port, "space-token");
    const result = await runCli(
      ["hmux", "attach", "--name", "space-session", "--space-id", "space-a"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("space-a/term:standalone-a");
    expect(requests).toEqual([
      {
        name: "space-session",
        spaceId: "space-a",
        desktopId: "space-a",
      },
    ]);

    const conflict = await runCli(
      [
        "hmux",
        "attach",
        "--name",
        "space-session",
        "--space-id",
        "space-a",
        "--desktop-id",
        "space-b",
      ],
      isolatedEnvironment({ HOME: home }),
    );
    expect(conflict.code).toBe(1);
    expect(requests).toHaveLength(1);
  });

  it.each([["status"], ["--", "--help"], ["--", "-h"]])("sends %s %s through the authenticated semantic app broker", async (...message) => {
    let request;
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { ...requestIdentity(incoming), body: JSON.parse(body) };
        respondJson(response, {
          ok: true,
          input: {
            sessionId: "managed-session-1",
            workspaceId: "workspace-1",
            receipt: {
              terminalEpoch: "terminal-epoch-1",
              text: { recordId: "9", state: "written_to_pty" },
              submit: { recordId: "10", state: "written_to_pty" },
            },
          },
        });
      }),
    );

    const { home, dureDir } = homeWithServer(
      "hebbian-cli-hmux-send-",
      port,
      "managed-token",
    );
    writeManagedAgentRegistry(dureDir);

    const result = await runCli(
      ["send", "hebbian-frontend", ...message],
      colorCapableEnvironment({ HOME: home }),
    );

    // This fixture app advertises no draft guard, so the send is unguarded.
    expect(result).toMatchObject({ code: 0 });
    expect(result.stderr).toContain("the running Dure app predates draft-guarded input");
    expect(result.stdout).toContain("receipt 10");
    expect(request).toEqual({
      method: "POST",
      url: "/hmux/input",
      authorization: "Bearer managed-token",
      body: {
        target: {
          schemaVersion: 1,
          targetPanelId: "agent:agent-1",
          hostId: "local",
          sessionId: "managed-session-1",
          workspaceId: "workspace-1",
        },
        text: SEND_HEADER + message.at(-1),
        enter: true,
        idempotencyKey: expect.stringMatching(
          /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
        ),
      },
    });
  });

  it("does not retry after the app claims semantic input and times out", async () => {
    const requests = [];
    const port = await startAppServer(
      withBody((_incoming, response, body) => {
        requests.push(JSON.parse(body));
        respondJson(
          response,
          {
            ok: false,
            error: {
              code: "frontend_timeout",
              deliveryState: "claimed",
              requestId: "input_retry-safe-1",
              message: "HebbianIDE claimed but did not complete the pane request",
            },
          },
          504,
        );
      }),
    );

    const { home, dureDir } = homeWithServer(
      "hebbian-cli-hmux-send-retry-",
      port,
      "managed-token",
    );
    writeManagedAgentRegistry(dureDir);

    const result = await runCli(
      [
        "send",
        "hebbian-frontend",
        "--idempotency-key",
        "retry-safe-1",
        "status",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result.code).toBe(1);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain(
      "HebbianIDE claimed but did not complete the pane request",
    );
    expect(result.stderr).toContain("idempotency key: retry-safe-1");
    expect(requests).toEqual([
      {
        target: {
          schemaVersion: 1,
          targetPanelId: "agent:agent-1",
          hostId: "local",
          sessionId: "managed-session-1",
          workspaceId: "workspace-1",
        },
        text: `${SEND_HEADER}status`,
        enter: true,
        idempotencyKey: "retry-safe-1",
      },
    ]);
  });

  it("does not retry a dropped semantic-input response", async () => {
    const requests = [];
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        requests.push(JSON.parse(body));
        if (requests.length === 1) {
          incoming.socket.destroy();
          return;
        }
        respondJson(response, {
          ok: true,
          input: {
            receipt: {
              requestId: "controller-input-after-drop",
              controllerGeneration: "3",
              state: "written_to_pty",
            },
          },
        });
      }),
    );

    const { home, dureDir } = homeWithServer(
      "hebbian-cli-hmux-send-drop-",
      port,
      "managed-token",
    );
    writeManagedAgentRegistry(dureDir);

    const result = await runCli(
      [
        "send",
        "hebbian-frontend",
        "--idempotency-key",
        "dropped-response-1",
        "status",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result.code).toBe(1);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("idempotency key: dropped-response-1");
    expect(requests).toHaveLength(1);
    expect(requests[0].idempotencyKey).toBe("dropped-response-1");
  });

  it("routes an SSH Hmux Agent through the same exact pane API instead of legacy SSH send", async () => {
    let request;
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = {
          url: incoming.url,
          authorization: incoming.headers.authorization,
          body: JSON.parse(body),
        };
        respondJson(response, {
          ok: true,
          input: {
            hostId: "host-remote",
            sessionId: "remote-session-1",
            workspaceId: "remote-workspace-1",
            receipt: {
              terminalEpoch: "remote-terminal-epoch-1",
              text: { recordId: "41", state: "written_to_pty" },
              submit: { recordId: "42", state: "written_to_pty" },
            },
          },
        });
      }),
    );

    const { home, dureDir } = homeWithServer(
      "dure-cli-hmux-remote-send-",
      port,
      "remote-token",
    );
    writeManagedAgentRegistry(dureDir, {
      id: "agent-remote",
      name: "remote-codex",
      project: "Remote",
      provider: "codex",
      kind: "ssh",
      sessionId: "remote-session-1",
      remoteTmux: "legacy-decoy",
      runtimeBinding: {
        runtime: "hmux_managed_v1",
        source: "ssh",
        hostId: "host-remote",
        sessionId: "remote-session-1",
        workspaceId: "remote-workspace-1",
        createIdempotencyKey: "create-remote-1",
        commandBridgeNonce: "bridge-remote",
      },
    });

    const result = await runCli(
      ["send", "remote-codex", "status"],
      isolatedEnvironment({ HOME: home }),
    );

    // This fixture app advertises no draft guard, so the send is unguarded.
    expect(result).toMatchObject({ code: 0 });
    expect(result.stderr).toContain("the running Dure app predates draft-guarded input");
    expect(result.stdout).toContain("receipt 42");
    expect(request).toEqual({
      url: "/hmux/input",
      authorization: "Bearer remote-token",
      body: {
        target: {
          schemaVersion: 1,
          targetPanelId: "agent:agent-remote",
          hostId: "host-remote",
          sessionId: "remote-session-1",
          workspaceId: "remote-workspace-1",
        },
        text: `${SEND_HEADER}status`,
        enter: true,
        idempotencyKey: expect.stringMatching(
          /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
        ),
      },
    });
  });

  it("refuses non-interactive remove without --yes and sends no request", async () => {
    let requested = false;
    const port = await startAppServer((_incoming, response) => {
      requested = true;
      respondJson(response, { ok: true });
    });

    const { home } = homeWithServer("hebbian-cli-hmux-stop-", port, "stop-token");
    // runCli opens stdin as ignore, so the non-interactive confirmation check runs.
    const result = await runCli(
      ["remove", "--name", "victim"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain("--yes");
    expect(requested).toBe(false);
  });

  it("confirms a removal with --yes by sending confirm to the destructive route", async () => {
    let request;
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { url: incoming.url, body: JSON.parse(body) };
        respondJson(response, {
          ok: true,
          agent: { name: "victim" },
          stop: {
            outcome: "stopped",
            sessionId: "session-1",
            workspaceId: "workspace-1",
          },
        });
      }),
    );

    const { home } = homeWithServer(
      "hebbian-cli-hmux-stop-yes-",
      port,
      "stop-token",
    );
    const result = await runCli(
      ["remove", "--name", "victim", "--yes"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(request).toEqual({
      url: "/hmux/stop",
      body: { name: "victim", confirm: true },
    });
  });

  it("reports exact cleanup when the managed provider already exited", async () => {
    const port = await startAppServer((incoming, response) => {
      incoming.resume();
      incoming.on("end", () => {
        respondJson(response, {
          ok: true,
          agent: { name: "dure-orch" },
          cleanup: {
            outcome: "cleaned",
            sourceState: "retired",
            sessionId: "agent-old",
            workspaceId: "workspace-1",
          },
        });
      });
    });

    const { home } = homeWithServer(
      "dure-cli-hmux-cleanup-exited-",
      port,
      "cleanup-token",
    );
    const result = await runCli(
      ["remove", "--name", "agent-old", "--yes"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("dure-orch exited registration cleaned");
    expect(result.stdout).toContain("retired, agent-old, workspace-1");
  });

  it.each([["remove", "agent-canonical"], ["remove", "--name", "agent-canonical"]].map((args) => [args]))(
    "reports a canonical stop receipt through %j", async (args) => {
      const requests = [];
      const port = await startAppServer(withBody((incoming, response, body) => {
        requests.push({ url: incoming.url, body: JSON.parse(body) });
        respondJson(response, { ok: true, agent: { id: "agent-canonical", name: "worker" },
          dispatchStop: { status: "workspace_preserved", operationId: "stop-1" } });
      }));
      const { home } = homeWithServer("dure-stop-canonical-", port, "stop-token");
      const result = await runCli([...args, "--yes", "--json"], isolatedEnvironment({ HOME: home }));
      expect(result.code).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({ apiVersion: "dure.agent-stop/v1", ok: true,
        dispatchStop: { operationId: "stop-1", status: "workspace_preserved" } });
      expect(requests).toEqual([{ url: "/hmux/stop", body: { name: "agent-canonical", confirm: true } }]);
    },
  );

  it.each([["remove", "agent-scheduled-1"], ["remove", "--name", "nightly-review"]].map((args) => [args]))(
    "stops a Run the app has not opened through its backend Run record via %j", async (args) => {
      const appRequests = [];
      const port = await startAppServer(withBody((incoming, response, body) => {
        appRequests.push({ url: incoming.url, body: JSON.parse(body) });
        respondJson(response, { ok: false, error: { code: "pane_not_found",
          message: `Hmux agent ${JSON.parse(body).name} was not found` } }, 409);
      }));
      const root = scheduledRunBackendFixture(port);
      const result = await runCli([...args, "--yes", "--json"], isolatedEnvironment({
        HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
        PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log,
      }));
      expect(result.stderr).toBe("");
      expect(result.code).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({ apiVersion: "dure.agent-stop/v1", ok: true,
        agent: { id: "agent-scheduled-1", name: "nightly-review" },
        dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve",
          spawnOperationId: "spawn-scheduled-1" } });
      expect(appRequests).toEqual([{ url: "/hmux/stop", body: { name: args.at(-1), confirm: true } }]);
      const backendRequests = readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line));
      expect(backendRequests).toEqual([
        { operation: "agent_spawn.list", body: { schemaVersion: 1, selector: args.at(-1) } },
        { operation: "dispatch.stop.status", body: { schemaVersion: 1, spawnOperationId: "spawn-scheduled-1" } },
        { operation: "dispatch.stop.preview", body: { schemaVersion: 1, spawnOperationId: "spawn-scheduled-1",
          workspaceDisposition: "preserve" } },
        { operation: "dispatch.stop.apply", body: { schemaVersion: 1, operationId: "dispatch-stop-1",
          planToken: `sha256:${"a".repeat(64)}`, expectedJournalRevision: 1 } },
      ]);
    },
  );

  it.each([["remove", "agent-scheduled-1"], ["remove", "--name", "nightly-review"]].map((args) => [args]))(
    "stops a Run through its backend Run record on a host without the Dure app via %j", async (args) => {
      const root = scheduledRunBackendFixture();
      const result = await runCli([...args, "--yes", "--json"], isolatedEnvironment({
        HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
        PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log,
      }));
      expect(result.stderr).toBe("");
      expect(result.code).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({ apiVersion: "dure.agent-stop/v1", ok: true,
        agent: { id: "agent-scheduled-1", name: "nightly-review" },
        dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve" } });
      expect(readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation))
        .toEqual(["agent_spawn.list", "dispatch.stop.status", "dispatch.stop.preview", "dispatch.stop.apply"]);
    },
  );

  it("prunes a schedule's idle Runs through the dure remove path only after --yes", async () => {
    const appRequests = [];
    const port = await startAppServer(withBody((incoming, response, body) => {
      appRequests.push({ url: incoming.url, body: JSON.parse(body) });
      respondJson(response, { ok: false, error: { code: "pane_not_found", message: "Hmux agent was not found" } }, 409);
    }));
    const root = scheduledRunBackendFixture(port);
    const env = isolatedEnvironment({ HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
      PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log });
    const operations = () => readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation);

    const preview = await runCli(["schedule", "prune", "nightly"], env);
    expect(preview).toMatchObject({ code: 0, stderr: "" });
    expect(preview.stdout).toContain("Schedule nightly: 1 idle Run would be stopped; workspaces are kept.");
    expect(preview.stdout).toContain("nightly-stuck\tWaiting for input; awaiting report");
    expect(preview.stdout).toContain("Left alone: 1 working.");
    expect(preview.stdout).toContain("Stop them: dure schedule prune nightly --backend remote-a --yes");
    expect(appRequests).toEqual([]);
    expect(operations()).toEqual(["schedule.occurrences"]);

    const applied = await runCli(["schedule", "prune", "nightly", "--yes", "--json"], env);
    expect(applied.stderr).toBe("");
    expect(applied.code).toBe(0);
    expect(JSON.parse(applied.stdout)).toMatchObject({ kind: "dure.schedules.prune", applied: true,
      runs: [{ idempotencyKey: "nightly-stuck", operationId: "spawn-scheduled-1", stop: { ok: true,
        agent: { id: "agent-scheduled-1" }, dispatchStop: { status: "workspace_preserved",
          workspaceDisposition: "preserve" } } }],
      skipped: { providerWorking: 1 } });
    // The app is asked first, by Agent ID, exactly as dure remove asks it.
    expect(appRequests).toEqual([{ url: "/hmux/stop", body: { name: "agent-scheduled-1", confirm: true } }]);
    expect(operations()).toEqual(["schedule.occurrences", "schedule.occurrences", "agent_spawn.list",
      "agent_spawn.list", "dispatch.stop.status", "dispatch.stop.preview", "dispatch.stop.apply"]);
  });

  it("re-plans a saved stop that names an earlier runtime generation", async () => {
    const root = scheduledRunBackendFixture();
    const result = await runCli(["remove", "agent-scheduled-1", "--yes", "--json"], isolatedEnvironment({
      HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
      PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log, DURE_FAKE_BACKEND_STALE_PLAN: "1",
    }));
    expect(result.stderr).toBe("");
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: true,
      dispatchStop: { operationId: "dispatch-stop-1", status: "workspace_preserved" } });
    expect(readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line))).toEqual([
      { operation: "agent_spawn.list", body: { schemaVersion: 1, selector: "agent-scheduled-1" } },
      { operation: "dispatch.stop.status", body: { schemaVersion: 1, spawnOperationId: "spawn-scheduled-1" } },
      { operation: "dispatch.stop.apply", body: { schemaVersion: 1, operationId: "dispatch-stop-0",
        planToken: `sha256:${"0".repeat(64)}`, expectedJournalRevision: 1 } },
      { operation: "dispatch.stop.preview", body: { schemaVersion: 1, spawnOperationId: "spawn-scheduled-1",
        workspaceDisposition: "preserve" } },
      { operation: "dispatch.stop.apply", body: { schemaVersion: 1, operationId: "dispatch-stop-1",
        planToken: `sha256:${"a".repeat(64)}`, expectedJournalRevision: 1 } },
    ]);
  });

  it("names the missing app as JSON when no app or Run record matches", async () => {
    const root = scheduledRunBackendFixture();
    const result = await runCli(["remove", "ghost", "--yes", "--json"], isolatedEnvironment({
      HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
      PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log,
    }));
    expect(result.code).toBe(1);
    expect(JSON.parse(result.stdout)).toMatchObject({ apiVersion: "dure.agent-stop/v1", ok: false,
      error: { code: "app_server_not_found" } });
    expect(readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation))
      .toEqual(["agent_spawn.list"]);
  });

  // A name can hold a slash, so the Run records are asked for it as a whole.
  it.each([[["remove", "project/worker"], ["agent_spawn.list"]],
    [["remove", "agent-scheduled-1", "--target-panel-id", "pane-1"], []]])(
    "still requires the app for %j and changes nothing on the backend", async (args, asked) => {
      const root = scheduledRunBackendFixture();
      const result = await runCli([...args, "--yes", "--json"], isolatedEnvironment({
        HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
        PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log,
      }));
      expect(result.code).toBe(1);
      expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { code: "app_server_not_found" } });
      expect(existsSync(root.log) ? readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation) : [])
        .toEqual(asked);
    },
  );

  it("stops a headless Run on the backend --backend selects when the app does not present it", async () => {
    const appRequests = [];
    const port = await startAppServer(withBody((incoming, response, body) => {
      appRequests.push({ url: incoming.url, body: JSON.parse(body) });
      respondJson(response, { ok: false, error: { code: "pane_not_found", message: "Hmux agent was not found" } }, 409);
    }));
    const root = scheduledRunBackendFixture(port);
    // Another profile is the default, so only --backend reaches remote-a.
    const profiles = JSON.parse(readFileSync(join(root.root, "backend-profiles.json"), "utf8"));
    profiles.profiles = [{ ...profiles.profiles[0], default: false }, { ...profiles.profiles[0], id: "local-default",
      default: true, transport: { kind: "local", endpoint: { kind: "unix_socket", path: join(root.root, "none.sock") } },
      auth: { kind: "peer" }, trust: { kind: "local_peer" } }];
    writeFileSync(join(root.root, "backend-profiles.json"), JSON.stringify(profiles), { mode: 0o600 });
    const result = await runCli(["remove", "agent-scheduled-1", "--backend", "remote-a", "--yes", "--json"],
      isolatedEnvironment({ HOME: root.root, DURE_HOME: root.root,
        PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log }));
    expect(result.stderr).toBe("");
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: true, agent: { id: "agent-scheduled-1" },
      dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve" } });
    // The app has no preview capability. A name alone could match a local
    // Agent, so the unlisted Run stays on the selected backend throughout.
    expect(appRequests).toEqual([]);
    expect(readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation))
      .toEqual(["agent_spawn.list", "dispatch.stop.status", "dispatch.stop.preview", "dispatch.stop.apply"]);
  });

  it("keeps the app's not-found answer when the backend has no Run record either", async () => {
    const port = await startAppServer(withBody((_incoming, response) => {
      respondJson(response, { ok: false, error: { code: "pane_not_found", message: "Hmux agent ghost was not found" } }, 409);
    }));
    const root = scheduledRunBackendFixture(port);
    const result = await runCli(["remove", "ghost", "--yes", "--json"], isolatedEnvironment({
      HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
      PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log,
    }));
    expect(result.code).toBe(1);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { code: "pane_not_found" } });
    expect(readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation))
      .toEqual(["agent_spawn.list"]);
  });

  it("preserves partial cleanup evidence and failure exit status as JSON", async () => {
    const port = await startAppServer(withBody((_incoming, response) => {
      respondJson(response, { ok: false, dispatchStop: { status: "workspace_preserved" },
        error: { code: "agent_dispatch_stop_cleanup_failed", message: "Retry cleanup" } });
    }));
    const { home } = homeWithServer("dure-stop-failed-", port, "stop-token");
    const result = await runCli(["remove", "worker", "--yes", "--json"], isolatedEnvironment({ HOME: home }));
    expect(result.code).toBe(1);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, dispatchStop: { status: "workspace_preserved" } });
  });

  it("still takes just one selector for stop", async () => {
    const { home, dureDir } = isolatedHome("dure-stop-single-");
    const result = await runCli(["stop", "worker", "another-agent", "--yes"], isolatedEnvironment({
      HOME: home, DURE_HOME: dureDir, HMUX_DISCOVERY_ROOT: join(home, "discovery"),
    }));
    expect(result.code).toBe(1);
    expect(result.stderr).toContain("Usage:");
  });

  it("removes only whole IDs and continues after a name or operation ID fails", async () => {
    const root = scheduledRunBackendFixture();
    const result = await runCli(["remove", "nightly-review", "spawn-scheduled-1", "agent-scheduled-1",
      "--backend", "remote-a", "--yes", "--json"], isolatedEnvironment({ HOME: root.root, DURE_HOME: root.root,
      PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log }));
    expect(result.code).toBe(1);
    expect(JSON.parse(result.stdout)).toMatchObject([
      { agentId: "nightly-review", ok: false, error: { code: "agent_id_not_found" } },
      { agentId: "spawn-scheduled-1", ok: false, error: { code: "agent_id_not_found" } },
      { agentId: "agent-scheduled-1", ok: true, dispatchStop: { status: "workspace_preserved" } },
    ]);
    expect(readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation))
      .toEqual(["agent_spawn.list", "agent_spawn.list", "agent_spawn.list", "dispatch.stop.status",
        "dispatch.stop.preview", "dispatch.stop.apply"]);
  });

  it("sends only exact IDs to the app and gives a receipt for each", async () => {
    const calls = [];
    const port = await startAppServer(withBody((_incoming, response, body) => {
      calls.push(JSON.parse(body));
      respondJson(response, { ok: true, cleanup: { sourceState: "exited" } });
    }));
    const { home } = homeWithServer("dure-remove-batch-", port, "stop-token");
    const result = await runCli(["remove", "agent-a", "agent-b", "--backend", "local", "--yes", "--json"],
      isolatedEnvironment({ HOME: home }));
    expect(result.code).toBe(0);
    expect(calls).toEqual(["agent-a", "agent-b"].map((agentId) => ({ agentId, backendProfileId: "local", confirm: true })));
    expect(JSON.parse(result.stdout)).toMatchObject([{ agentId: "agent-a", ok: true }, { agentId: "agent-b", ok: true }]);
  });

  it.each([["--all"], ["another-agent", "--target-panel-id", "pane"], ["worker"], ["--name", "second"], ["--backend"], ["--backend", "a", "--backend", "b"]]
    .map((args) => [args]))(
    "rejects unsupported or ambiguous stop and remove arguments %j before sending a request", async (extra) => {
      let requested = false;
      const port = await startAppServer((_incoming, response) => { requested = true; respondJson(response, { ok: true }); });
      const { home } = homeWithServer("dure-stop-invalid-", port, "stop-token");
      for (const command of ["stop", "remove"]) {
        const result = await runCli([command, "worker", "--yes", ...extra], isolatedEnvironment({ HOME: home }));
        expect(result.code).toBe(1);
        if (extra.length === 1 && extra[0] === "--backend") {
          expect(result.stderr).toBe("--backend needs a backend profile ID.\n");
        } else {
          expect(result.stderr).toContain("Usage:");
        }
      }
      expect(requested).toBe(false);
    },
  );

  it("plain stop and hmux stop keep the Agent without --yes or --keep, and never remove on an older backend", async () => {
    let appCalled = false;
    const port = await startAppServer((_incoming, response) => {
      appCalled = true;
      respondJson(response, { ok: true });
    });
    const root = scheduledRunBackendFixture(port, { extraCapabilities: ["agent_runtime.projection.inspect", "agent_runtime.stop"] });
    const environment = isolatedEnvironment({ HOME: root.root, DURE_HOME: root.root, DURE_BACKEND_PROFILE: "remote-a",
      PATH: `${root.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: root.log });
    for (const args of [
      ["stop", "agent-scheduled-1", "--json"],
      ["stop", "agent-scheduled-1", "--keep", "--json"],
      ["stop", "agent-scheduled-1", "--yes", "--json"],
      ["hmux", "stop", "--name", "nightly-review", "--json"],
    ]) {
      const result = await runCli(args, environment);
      expect(result).toMatchObject({ code: 0, stderr: "" });
      const parsed = JSON.parse(result.stdout);
      expect(parsed).toMatchObject({ apiVersion: "dure.agent-stop/v1", ok: true, kept: true,
        agent: { id: "agent-scheduled-1", name: "nightly-review" },
        next: { resume: ["runs", "resume", "agent-scheduled-1", "--backend", "remote-a", "--confirm-restart"],
          remove: ["remove", "agent-scheduled-1", "--backend", "remote-a", "--yes"] } });
      expect(parsed).not.toHaveProperty("notice");
      expect(parsed).not.toHaveProperty("stakeUnknown");
    }
    const text = await runCli(["hmux", "stop", "--name", "nightly-review"], environment);
    expect(text).toMatchObject({ code: 0, stderr: "" });
    expect(text.stdout).toContain("nightly-review stopped. The Agent is kept");
    expect(text.stdout).not.toContain("January 2027");
    expect(appCalled).toBe(false);
    const ops = readFileSync(root.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation);
    expect(ops).toContain("agent_runtime.stop");
    expect(ops).not.toContain("dispatch.stop.preview");
    expect(ops).not.toContain("dispatch.stop.apply");

    // An older backend that inspects runtime state but lacks agent_runtime.stop
    // refuses at the stop step instead of falling back to removal.
    const older = scheduledRunBackendFixture(port, { extraCapabilities: ["agent_runtime.projection.inspect"] });
    const refused = await runCli(["stop", "agent-scheduled-1", "--json"], isolatedEnvironment({
      HOME: older.root, DURE_HOME: older.root, DURE_BACKEND_PROFILE: "remote-a",
      PATH: `${older.bin}:${process.env.PATH}`, DURE_FAKE_BACKEND_LOG: older.log,
    }));
    expect(refused.code).toBe(1);
    expect(JSON.parse(refused.stdout)).toMatchObject({ apiVersion: "dure.agent-stop/v1", ok: false,
      agent: { id: "agent-scheduled-1", name: "nightly-review" },
      error: { code: "backend_transport_profile_capability_missing" } });
    expect(appCalled).toBe(false);
    const olderOps = readFileSync(older.log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation);
    expect(olderOps).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
  });

  it("prints stop and remove help without a running app", async () => {
    const home = mkdtempSync(join(tmpdir(), "dure-stop-help-"));
    temporaryRoots.push(home);
    for (const args of [["stop", "--help"], ["hmux", "stop", "--help"]]) {
      const result = await runCli(args, isolatedEnvironment({ HOME: home }));
      expect(result.code).toBe(0);
      expect(result.stdout).toContain("dure stop <agent-name-or-id>");
      expect(result.stdout).toContain("--keep is the default and is still accepted.");
      expect(result.stdout).toContain("dure remove AGENT");
      expect(result.stdout).not.toContain("January 2027");
    }
    const removal = await runCli(["remove", "--help"], isolatedEnvironment({ HOME: home }));
    expect(removal.code).toBe(0);
    expect(removal.stdout).toContain("dure remove <agent-name-or-id>");
    expect(removal.stdout).toContain("dispatch.stop");
  });

  it.each([
    ["adopt", "--name", "project/agent"],
    ["adopt", "--name", "project/agent", "--confirm-restart"],
    ["adopt", "--from-session", "term-legacy-cli", "--target-panel-id",
      "term:term-legacy-cli", "--provider", "claude", "--agent-name", "legacy-claude"],
    ["migrate", "--name", "project/agent", "--confirm-restart"],
  ])("refuses the retired hmux %s at once and points to pane refresh", async (...args) => {
    const requests = [];
    const port = await startAppServer((incoming, response) => {
      requests.push(requestIdentity(incoming));
      respondJson(response, { ok: false }, 504);
    });
    const { home } = homeWithServer("dure-cli-hmux-adopt-", port, "adopt-token");

    const result = await runCli(["hmux", ...args], isolatedEnvironment({ HOME: home }));

    expect(result.code).toBe(2);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("hmux_adopt_retired");
    expect(result.stderr).toContain(`dure hmux ${args[0]}`);
    expect(result.stderr).toContain("dure client pane state <panel-id>");
    expect(result.stderr).toContain("dure client pane act <panel-id> refresh");
    expect(requests).toEqual([]);
  });

  it("reports the retired hmux adopt as a JSON error", async () => {
    const home = mkdtempSync(join(tmpdir(), "dure-cli-hmux-adopt-json-"));
    temporaryRoots.push(home);

    const result = await runCli(
      ["hmux", "adopt", "--name", "project/agent", "--json"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result.code).toBe(2);
    expect(result.stdout).toBe("");
    expect(JSON.parse(result.stderr)).toMatchObject({
      apiVersion: "dure.hmux/v1",
      kind: "dure.hmux.error",
      error: { code: "hmux_adopt_retired" },
    });
  });

  it("no longer lists hmux adopt in its usage", async () => {
    const home = mkdtempSync(join(tmpdir(), "dure-cli-hmux-usage-"));
    temporaryRoots.push(home);

    const usage = await runCli(["hmux"], isolatedEnvironment({ HOME: home }));
    const help = await runCli(["--help"], isolatedEnvironment({ HOME: home }));

    expect(usage.code).toBe(0);
    expect(usage.stdout).toContain("dure hmux rehost");
    expect(usage.stdout).not.toMatch(/hmux (adopt|migrate)/);
    expect(help.stdout).toContain("dure hmux rehost");
    expect(help.stdout).not.toMatch(/hmux (adopt|migrate)/);
  });

  it("rehosts a managed Agent with an exact pane and restart confirmation", async () => {
    let request;
    const conversationId = "019fa342-4698-78b2-a47d-784690b3c756";
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { ...requestIdentity(incoming), body: JSON.parse(body) };
        respondJson(response, {
          ok: true,
          rehost: {
            outcome: "rehosted",
            conversationId,
          },
          pane: {
            desktopId: "desktop-1",
            panelId: "agent:agent-1",
            sessionId: "hmux_recovery_1234",
            workspaceId: "workspace-1",
          },
        });
      }),
    );

    const { home } = homeWithServer(
      "hebbian-cli-hmux-rehost-",
      port,
      "rehost-token",
    );
    const result = await runCli(
      [
        "hmux",
        "rehost",
        "--name",
        "HebbianIDE/hebbian-frontend",
        "--target-panel-id",
        "agent:agent-1",
        "--conversation-id",
        conversationId,
        "--operation-id",
        "fix_main_stalled_output_20260813_v1",
        "--confirm-restart",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("rehosted");
    expect(result.stdout).toContain(`conversation ${conversationId}`);
    expect(request).toEqual({
      method: "POST",
      url: "/hmux/rehost",
      authorization: "Bearer rehost-token",
      body: {
        name: "HebbianIDE/hebbian-frontend",
        targetPanelId: "agent:agent-1",
        conversationId,
        operationId: "fix_main_stalled_output_20260813_v1",
        confirmRestart: true,
      },
    });
  });

  it.each([
    [["--confirm-restart"], "rehost_name_projection_unavailable"],
    [["--operation-id", "existing-operation"], "rehost_backend_execution_unavailable"],
    [["--fresh", "--confirm-restart"], "rehost_backend_execution_unavailable"],
    [["--permission-mode", "default"], "rehost_backend_execution_unavailable"],
  ])("does not route backend-selected rehost options %j into the app authority", async (extra, expectedError) => {
    let requests = 0;
    const port = await startAppServer((_incoming, response) => {
      requests++;
      respondJson(response, { ok: false, error: { message: "wrong authority" } });
    });
    const { home } = homeWithServer("dure-rehost-route-", port, "fixture-token");
    const result = await runCli(
      ["hmux", "rehost", "--name", "worker", "--backend", "another-backend", ...extra],
      isolatedEnvironment({ HOME: home }),
    );
    expect(result.code).toBe(1);
    expect(requests).toBe(0);
    expect(result.stderr).toContain(expectedError);
  });

  it("reports a committed rehost while pane projection is still converging", async () => {
    const conversationId = "019fa342-4698-78b2-a47d-784690b3c756";
    const port = await startAppServer((_incoming, response) => {
      respondJson(response, {
        ok: true,
        rehost: {
          outcome: "rehosted",
          presentation: "pending",
          conversationId,
          replacementSession: {
            sessionId: "hmux_recovery_1234",
            workspaceId: "workspace-1",
          },
        },
      });
    });

    const { home } = homeWithServer(
      "hebbian-cli-hmux-rehost-pending-",
      port,
      "rehost-pending-token",
    );
    const result = await runCli(
      [
        "hmux",
        "rehost",
        "--name",
        "HebbianIDE/hebbian-frontend",
        "--target-panel-id",
        "agent:agent-1",
        "--confirm-restart",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("runtime rehost committed");
    expect(result.stdout).toContain("pane projection pending");
    expect(result.stdout).toContain("hmux_recovery_1234, workspace-1");
    expect(result.stdout).toContain(`conversation ${conversationId}`);
  });

  it("requests an explicit fresh managed replacement without conversation identity", async () => {
    let request;
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { ...requestIdentity(incoming), body: JSON.parse(body) };
        respondJson(response, {
          ok: true,
          rehost: {
            action: "replace_ai_provider_with_fresh_conversation",
            outcome: "rehosted_fresh",
          },
          pane: {
            desktopId: "desktop-1",
            panelId: "agent:agent-1",
            sessionId: "session-fresh",
            workspaceId: "workspace-1",
          },
        });
      }),
    );

    const { home } = homeWithServer(
      "dure-cli-hmux-fresh-rehost-",
      port,
      "fresh-rehost-token",
    );
    const result = await runCli(
      [
        "hmux",
        "rehost",
        "--name",
        "generation-conflict",
        "--target-panel-id",
        "agent:agent-1",
        "--fresh",
        "--confirm-restart",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("rehosted_fresh");
    expect(request).toEqual({
      method: "POST",
      url: "/hmux/rehost",
      authorization: "Bearer fresh-rehost-token",
      body: {
        name: "generation-conflict",
        targetPanelId: "agent:agent-1",
        freshStart: true,
        confirmRestart: true,
      },
    });
  });

  it("relaunches a managed Agent permission mode through the versioned rehost receipt", async () => {
    let request;
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { ...requestIdentity(incoming), body: JSON.parse(body) };
        respondJson(response, {
          ok: true,
          permissionModeRelaunch: {
            schema: "dure-agent-permission-mode-relaunch-v1",
            schemaVersion: 1,
            outcome: "relaunched",
            currentMode: "default",
            targetMode: "skip_permissions",
            restartImpact: "provider_process_restarted",
            sourceSessionId: "session-old",
            sourceWorkspaceId: "workspace-1",
            targetSessionId: "session-new",
            replayed: false,
          },
          pane: {
            desktopId: "desktop-1",
            panelId: "agent:agent-1",
            sessionId: "session-new",
            workspaceId: "workspace-1",
          },
        });
      }),
    );

    const { home } = homeWithServer(
      "dure-cli-permission-relaunch-",
      port,
      "permission-token",
    );
    const result = await runCli(
      [
        "hmux",
        "rehost",
        "--name",
        "HebbianIDE/hebbian-frontend",
        "--target-panel-id",
        "agent:agent-1",
        "--permission-mode",
        "skip_permissions",
        "--confirm-restart",
        "--json",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({
      schema: "dure-agent-permission-mode-relaunch-v1",
      schemaVersion: 1,
      outcome: "relaunched",
      currentMode: "default",
      targetMode: "skip_permissions",
    });
    expect(request).toEqual({
      method: "POST",
      url: "/hmux/rehost",
      authorization: "Bearer permission-token",
      body: {
        name: "HebbianIDE/hebbian-frontend",
        targetPanelId: "agent:agent-1",
        permissionMode: "skip_permissions",
        confirmRestart: true,
      },
    });
  });

  it("forwards an exact existing managed writer handoff without restart authority", async () => {
    let request;
    const conversationId = "019fa9b6-9907-70f2-877b-5f07907bd2ba";
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = {
          url: incoming.url,
          authorization: incoming.headers.authorization,
          body: JSON.parse(body),
        };
        respondJson(response, {
          ok: true,
          rehost: {
            outcome: "existing_writer_handoff",
            conversationId,
          },
          pane: {
            desktopId: "desktop-1",
            panelId: "agent:agent-1",
            sessionId: "session-existing",
            workspaceId: "workspace-1",
          },
        });
      }),
    );

    const { home } = homeWithServer(
      "dure-cli-hmux-handoff-",
      port,
      "handoff-token",
    );
    const result = await runCli(
      [
        "hmux",
        "rehost",
        "--name",
        "HebbianIDE/uiux-scroll-probe",
        "--target-panel-id",
        "agent:agent-1",
        "--conversation-id",
        conversationId,
        "--existing-session",
        "session-existing",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("existing_writer_handoff");
    expect(request).toEqual({
      url: "/hmux/rehost",
      authorization: "Bearer handoff-token",
      body: {
        name: "HebbianIDE/uiux-scroll-probe",
        targetPanelId: "agent:agent-1",
        conversationId,
        existingSessionId: "session-existing",
      },
    });
  });

  it("previews an Hmux class conversion without restart confirmation", async () => {
    let request;
    const conversationId = "019fa9b6-9907-70f2-877b-5f07907bd2ba";
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = {
          url: incoming.url,
          authorization: incoming.headers.authorization,
          body: JSON.parse(body),
        };
        respondJson(response, {
          ok: true,
          preview: true,
          conversion: {
            outcome: "refused",
            reason: "update_requires_confirmation",
            requiresConfirmation: true,
            targetClass: "managed",
            conversationId,
          },
        });
      }),
    );

    const { home } = homeWithServer(
      "hebbian-cli-hmux-convert-",
      port,
      "convert-token",
    );
    const result = await runCli(
      [
        "hmux",
        "convert",
        "--name",
        "standalone-session",
        "--target-panel-id",
        "agent:agent-1",
        "--to",
        "managed",
        "--agent-name",
        "managed-codex",
      ],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("preview: standalone-session → managed");
    expect(result.stdout).toContain(`conversation ${conversationId}`);
    expect(result.stdout).toContain("--confirm-restart");
    expect(request).toEqual({
      url: "/hmux/convert",
      authorization: "Bearer convert-token",
      body: {
        name: "standalone-session",
        targetPanelId: "agent:agent-1",
        to: "managed",
        agentName: "managed-codex",
      },
    });
  });

  it("dumps the workspace performance report as JSON", async () => {
    let request;
    const report = { sampleCount: 3, totals: { transitions: 3 } };
    // report의 형제 키 — 프레임 예산 스케줄러 레인 계측은 언랩에서 떨어지면
    // 안 된다(2026-08-04: 언랩이 키를 버려 실측이 앱 서버 직접 질의로 우회됨).
    const frameBudget = { catchup: { unitsRun: 2, msSpent: 1 } };
    const multiWindow = {
      complete: true,
      totals: { terminalSurfaces: 1, terminalModelBytes: 512 },
    };
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { ...requestIdentity(incoming), body };
        respondJson(response, {
          ok: true,
          report,
          frameBudget,
          multiWindow,
        });
      }),
    );

    const { home } = homeWithServer("hebbian-cli-perf-", port, "perf-token");
    const result = await runCli(["perf", "report", "--json"], isolatedEnvironment({
      HOME: home,
    }));

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toEqual({
      ...report,
      frameBudget,
      multiWindow,
      terminalGeometry: null,
      generatedAtMs: null,
    });
    expect(request).toEqual({
      method: "POST",
      url: "/perf/report",
      authorization: "Bearer perf-token",
      body: "{}",
    });
  });

  it("requests only the terminal-input performance projection", async () => {
    let request;
    const report = {
      schemaVersion: 1,
      projection: "terminal-input",
      complete: true,
      expectedWindowLabels: ["main"],
      missingWindowLabels: [],
      windows: [],
    };
    const port = await startAppServer(
      withBody((incoming, response, body) => {
        request = { ...requestIdentity(incoming), body };
        respondJson(response, {
          ok: true,
          projection: "terminal-input",
          report,
          generatedAtMs: 1_728_000_000_000,
        });
      }),
    );

    const { home } = homeWithServer(
      "hebbian-cli-perf-input-",
      port,
      "perf-input-token",
      ["performance_report.terminal_input_v1"],
    );
    const result = await runCli(
      ["perf", "report", "--projection", "terminal-input", "--json"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toEqual({
      ...report,
      generatedAtMs: 1_728_000_000_000,
    });
    expect(request).toEqual({
      method: "POST",
      url: "/perf/report",
      authorization: "Bearer perf-input-token",
      body: JSON.stringify({ projection: "terminal-input" }),
    });
  });

  it("fails closed when a running app ignores the requested projection", async () => {
    let requestCount = 0;
    const port = await startAppServer((_incoming, response) => {
      requestCount += 1;
      respondJson(response, {
        ok: true,
        report: { sampleCount: 3 },
      });
    });
    const { home } = homeWithServer(
      "hebbian-cli-perf-old-app-",
      port,
      "perf-old-app-token",
    );

    const result = await runCli(
      ["perf", "report", "--projection", "terminal-input", "--json"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result.code).toBe(1);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain(
      "running app does not advertise terminal-input performance reports",
    );
    expect(requestCount).toBe(0);
  });

  it("rejects a missing projection value before contacting the app", async () => {
    let requestCount = 0;
    const port = await startAppServer((_incoming, response) => {
      requestCount += 1;
      respondJson(response, { ok: true, report: {} });
    });
    const { home } = homeWithServer(
      "hebbian-cli-perf-missing-projection-",
      port,
      "perf-missing-projection-token",
    );

    const result = await runCli(
      ["perf", "report", "--projection"],
      isolatedEnvironment({ HOME: home }),
    );

    expect(result.code).toBe(1);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("--projection must be terminal-input");
    expect(requestCount).toBe(0);
  });

  it("reads a managed agent through an exact observer-only Hmux identity", async () => {
    const { home, dureDir } = isolatedHome("hebbian-cli-hmux-read-");
    const binDir = join(home, "bin");
    mkdirSync(binDir);
    const argumentsPath = join(home, "hmux-arguments.json");
    const hmuxPath = join(binDir, "hmux");
    writeFileSync(
      hmuxPath,
      `#!/usr/bin/env node
const { writeFileSync } = require("node:fs");
const args = process.argv.slice(2);
if (args[0] === "capabilities") {
  process.stdout.write(JSON.stringify({
    schemaVersion: 1,
    cliVersion: "0.1.4",
    capabilities: ["managed_screen_read_v1"],
  }));
} else if (args[0] === "--version") {
  process.stdout.write("hmux 0.1.4\\n");
} else {
  writeFileSync(process.env.HMUX_TEST_ARGUMENTS, JSON.stringify(args));
  process.stdout.write("managed screen\\n");
}
`,
    );
    chmodSync(hmuxPath, 0o755);
    writeManagedAgentRegistry(dureDir);
    const environment = isolatedEnvironment({
      DURE_HMUX_BIN: hmuxPath,
      HOME: home,
      HMUX_TEST_ARGUMENTS: argumentsPath,
    });

    const result = await runCli(
      ["read", "hebbian-frontend", "--lines", "7"],
      environment,
    );

    expect(result).toMatchObject({
      code: 0,
      stdout: "managed screen\n",
      stderr: "",
    });
    expect(JSON.parse(readFileSync(argumentsPath, "utf8"))).toEqual([
      "read",
      "managed-session-1",
      "--workspace",
      "workspace-1",
      "--lines",
      "7",
      "--deadline-ms",
      "2500",
    ]);
  });

  it("uses the channel-pinned Hmux binary for a development channel", async () => {
    const home = mkdtempSync(join(tmpdir(), "dure-cli-channel-hmux-"));
    temporaryRoots.push(home);
    const channel = "dev-uiux-fixture";
    const channelRoot = join(home, ".dure", "channels", channel);
    const channelBinRoot = join(
      home,
      ".local",
      "share",
      "hmux",
      "channels",
      channel,
      "bin",
    );
    const staleBinRoot = join(home, "stale-bin");
    mkdirSync(channelRoot, { recursive: true });
    mkdirSync(channelBinRoot, { recursive: true });
    mkdirSync(staleBinRoot, { recursive: true });
    writeManagedAgentRegistry(channelRoot, {
      id: "agent-channel",
      name: "channel-agent",
      project: "Dure",
      provider: "codex",
      sessionId: "managed-channel-session",
      runtimeBinding: {
        runtime: "hmux_managed_v1",
        source: "local",
        hostId: "local",
        sessionId: "managed-channel-session",
        workspaceId: "workspace-channel",
      },
    });
    const channelHmux = join(channelBinRoot, "hmux");
    writeFileSync(
      channelHmux,
      `#!/usr/bin/env node
process.stdout.write("channel hmux screen\\n");
`,
    );
    chmodSync(channelHmux, 0o755);
    const staleMarker = join(home, "stale-hmux-called");
    const staleHmux = join(staleBinRoot, "hmux");
    writeFileSync(
      staleHmux,
      `#!/usr/bin/env node
require("node:fs").writeFileSync(process.env.STALE_HMUX_MARKER, "called");
process.stdout.write("stale PATH hmux screen\\n");
`,
    );
    chmodSync(staleHmux, 0o755);

    const result = await runCli(
      ["read", "channel-agent"],
      isolatedEnvironment({
        DURE_APP_CHANNEL: channel,
        HEBBIAN_HMUX_BIN: staleHmux,
        HOME: home,
        PATH: `${staleBinRoot}:${process.env.PATH}`,
        STALE_HMUX_MARKER: staleMarker,
      }),
    );

    expect(result).toMatchObject({
      code: 0,
      stdout: "channel hmux screen\n",
      stderr: "",
    });
    expect(existsSync(staleMarker)).toBe(false);
  });

  it("diagnoses an older Hmux binary missing the bounded-read capability", async () => {
    const { home, dureDir } = isolatedHome("hebbian-cli-old-hmux-");
    const binDir = join(home, "bin");
    mkdirSync(binDir);
    const readAttemptPath = join(home, "unexpected-read");
    const hmuxPath = join(binDir, "hmux");
    writeFileSync(
      hmuxPath,
      `#!/bin/sh
case "$1" in
  capabilities)
    echo "unrecognized subcommand 'capabilities'" >&2
    exit 2
    ;;
  --version)
    echo "hmux 0.1.4"
    ;;
  *)
    printf 'called' >"$HMUX_TEST_READ_ATTEMPT"
    echo "unexpected argument '--workspace'" >&2
    exit 2
    ;;
esac
`,
    );
    chmodSync(hmuxPath, 0o755);
    writeManagedAgentRegistry(dureDir);

    const result = await runCli(["read", "hebbian-frontend"], isolatedEnvironment({
      HEBBIAN_HMUX_BIN: hmuxPath,
      HOME: home,
      HMUX_TEST_READ_ATTEMPT: readAttemptPath,
    }));

    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain("bounded_screen_read_v1");
    expect(result.stderr).toContain("hmux >= 0.2.2");
    expect(result.stderr).toContain("installed version 0.1.4");
    expect(result.stderr).toContain("pnpm hmux:install");
    expect(result.stderr).toContain("unexpected argument '--workspace'");
    expect(readFileSync(readAttemptPath, "utf8")).toBe("called");
  });

  it("resolves self via HMUX_SESSION_ID when HEBBIAN_SESSION is absent (managed agent, UC-16)", async () => {
    const { home, dureDir } = isolatedHome("hebbian-cli-self-");
    writeFileSync(
      join(dureDir, "agents.json"),
      JSON.stringify({ agents: [{ name: "codex-1", sessionId: "sess-xyz", project: "p" }] }),
    );
    const environment = colorCapableEnvironment({ HOME: home });
    for (const key of ["HEBBIAN_SESSION", "HEBBIAN_AGENT", "HMUX_SESSION_ID", "DURE_AGENT_ID"]) {
      delete environment[key];
    }
    // A managed Hmux runtime provides only the provider-neutral session identity.
    environment.HMUX_SESSION_ID = "sess-xyz";

    const result = await runCli(["whoami", "--json"], environment);
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      displayName: "codex-1",
      sessionId: "sess-xyz",
    });
  });

  it("fails self-resolution when no session env is present at all", async () => {
    const { home } = isolatedHome("hebbian-cli-noself-");
    const environment = isolatedEnvironment({ HOME: home });
    for (const key of ["HEBBIAN_SESSION", "HEBBIAN_AGENT", "HMUX_SESSION_ID", "DURE_AGENT_ID"]) {
      delete environment[key];
    }
    const result = await runCli(["whoami", "--json"], environment);
    expect(result.code).not.toBe(0);
  });
});
