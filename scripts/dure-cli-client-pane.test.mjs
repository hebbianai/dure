import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { requestAppControl } from "../cli/lib/app-control-client.mjs";
import { parseClientPresentationCommand } from "../cli/lib/client-presentation-command.mjs";
import { keyWaitOutcome } from "../cli/lib/app-ssh-host-key-wait.mjs";
import { handleMcpRequest } from "../cli/lib/orchestration-mcp-server.mjs";
import { installRemoteBackendFixture } from "./lib/dure-cli-ssh-fixture.mjs";
import { dispatchCliPaneActionRequest } from "../src/lib/cli/cliPaneActions";
import { dispatchCliDesktopPaneRequest } from "../src/lib/cli/cliDesktopPaneLifecycle";
import { chatPaneActionEntry } from "../src/lib/workspace/pane/chatPaneActions";
import { registerPaneActions } from "../src/lib/workspace/pane/paneActionRegistry";

// Both load the app's store, which needs a browser. No Space here has the pane.
vi.mock("@/lib/workspace/dock", () => ({
  resolvePaneById: async (paneId) => {
    const { PaneCommandError } = await import("../src/lib/workspace/pane/paneCommandError");
    throw new PaneCommandError("pane_not_found", `pane ${paneId} was not found`);
  },
}));
vi.mock("@/lib/workspace/window/spaceWindow", () => ({ thisWindowShows: () => true }));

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

function isolatedHome() {
  const home = mkdtempSync(join(tmpdir(), "dure-client-pane-"));
  temporaryRoots.push(home);
  const environment = { ...process.env, HOME: home, DURE_HOME: join(home, ".dure"), HMUX_DISCOVERY_ROOT: join(home, "hmux-discovery") };
  delete environment.DURE_APP_CHANNEL;
  delete environment.HEBBIAN_APP_CHANNEL;
  delete environment.DURE_BACKEND_PROFILE;
  delete environment.HMUX_SESSION_ID;
  delete environment.HMUX_WORKSPACE_ID;
  return { home, environment };
}

async function fixtureClient(handler, capabilities = ["pane_actions.arguments_results_v1", "terminal_pane.create_v1", "project_registration.add_v1", "unopened_agents.visibility_v1"], capabilityFeatures = undefined) {
  const requests = [];
  const server = createServer((incoming, response) => {
    let body = "";
    incoming.setEncoding("utf8");
    incoming.on("data", (chunk) => {
      body += chunk;
    });
    incoming.on("end", async () => {
      requests.push({
        method: incoming.method,
        url: incoming.url,
        authorization: incoming.headers.authorization,
        body: body ? JSON.parse(body) : null,
      });
      const result = (await handler?.(requests.at(-1))) ?? {
        status: 200,
        body: { ok: true },
      };
      response.writeHead(result.status, { "Content-Type": "application/json" });
      response.end(JSON.stringify(result.body));
    });
  });
  servers.push(server);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") {
    throw new Error("fixture client has no TCP port");
  }
  const fixture = isolatedHome();
  const controlRoot = join(fixture.home, ".dure");
  mkdirSync(controlRoot, { recursive: true });
  writeFileSync(
    join(controlRoot, "server.json"),
    JSON.stringify({
      schemaVersion: 1,
      apiVersion: 1,
      packageVersion: "0.1.4",
      buildId: "0.1.4+fixture",
      port: address.port,
      token: "client-control-token",
      channel: "stable",
      generation: "client-generation-1",
      capabilities,
      ...(capabilityFeatures && { capabilityFeatures }),
      processId: 42,
    }),
  );
  return { ...fixture, requests };
}

function terminalSpaces(fixture, names = ["First", "Selected"]) {
  const spaces = names.map((name, index) => ({
    id: `space-${index}`, name, kind: "desktop", windowLabel: index ? "win-100-2" : "main",
    panes: [{ id: `term:source-${index}`, type: "terminal", component: "terminal", agentId: null, title: "Terminal",
      binding: { schemaVersion: 1, runtime: "hmux_standalone_v1", source: "local", hostId: "local", sessionId: `source-${index}`, workspaceId: "native-source" } }],
  }));
  writeFileSync(join(fixture.home, ".dure", "agents.json"), JSON.stringify({ updatedAt: 1, agents: [], clientPresentation: {
    schemaVersion: 3, complete: true, spaces,
    limits: { maxSpaces: 64, maxPanesPerSpace: 128, maxTotalPanes: 512 },
    truncation: { spaces: false, panes: false, omittedSpaceCount: 0, omittedPaneCount: 0 },
  } }));
}

it("preserves proof and recovery guidance for a pane action that never started", async () => {
  const fixture = await fixtureClient(async ({ body }) => {
    let receipt;
    await dispatchCliPaneActionRequest({ reqId: "absent", action: "pane.act", params: body }, {
      claim: async () => true, isFallbackWindow: () => true, delay: async () => {},
      complete: async (_id, result) => { receipt = result; },
    });
    return { status: 200, body: receipt };
  });
  const result = await runCli(["client", "pane", "act", "absent", "mobile.install", "--idempotency-key", "first", "--json"], fixture.environment);
  expect(result.code).toBe(2);
  expect(JSON.parse(result.stderr)).toMatchObject({ error: { code: "pane_not_found", execution: "not_started", retryable: false } });
  expect(JSON.parse(result.stderr).error.nextAction).toContain("new idempotency key");
  expect(fixture.requests).toHaveLength(1);
});

it("shows an exact Space through the same app transaction from CLI and MCP", async () => {
  const fixture = await fixtureClient((request) => ({ status: 200,
    body: { ok: true, space: { spaceId: request.body.spaceId, active: true } } }));
  const result = await runCli(["client", "space", "show", "space-hidden", "--json"], fixture.environment);
  expect(result.code, result.stderr).toBe(0);
  expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.client_space.show", space: { spaceId: "space-hidden", active: true } });
  const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
    name: "app_space_show", arguments: { spaceId: "space-hidden" } } }, { DURE_HOME: join(fixture.home, ".dure") });
  expect(mcp.isError).toBe(false);
  expect(fixture.requests.map(({ url, body }) => ({ url, body }))).toEqual([
    { url: "/space/activate", body: { spaceId: "space-hidden" } },
    { url: "/space/activate", body: { spaceId: "space-hidden" } },
  ]);
});

it("does not accept the wrong Space as a successful activation", async () => {
  const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, space: { spaceId: "other", active: true } } }));
  const result = await runCli(["client", "space", "show", "space-hidden", "--json"], fixture.environment);
  expect(result.code).not.toBe(0);
  expect(JSON.parse(result.stderr)).toMatchObject({ error: { code: "client_response_invalid" } });
});

describe("Dure Space creation CLI", () => {
  it("creates named and default Spaces through the existing app transaction from CLI and MCP", async () => {
    const spaces = [];
    const fixture = await fixtureClient(async ({ url, body }) => {
      expect(url).toBe("/space/create");
      let receipt;
      await dispatchCliDesktopPaneRequest({ reqId: `create-${spaces.length}`, action: "space.create", params: body }, {
        claim: async () => true,
        complete: async (_id, result) => { receipt = result; },
        addSpace: (name) => {
          const space = { spaceId: `space-${spaces.length}`, name: name ?? "Workspace" };
          spaces.push(space);
          return space.spaceId;
        },
        waitForSpace: async () => ({}),
        spaceName: (id) => spaces.find((space) => space.spaceId === id)?.name,
      });
      return { status: 200, body: receipt };
    }, ["space.create_background_v1"]);
    const named = await runCli(["client", "space", "create", "--name", "  빌드 QA  ", "--json"], fixture.environment);
    expect(named.code, named.stderr).toBe(0);
    expect(JSON.parse(named.stdout)).toMatchObject({ kind: "dure.client_space.create", action: "create",
      space: { spaceId: "space-0", name: "빌드 QA", mounted: false } });
    const unnamed = await runCli(["client", "space", "create"], fixture.environment);
    expect(unnamed.code, unnamed.stderr).toBe(0);
    expect(unnamed.stdout).toContain("Space created");
    expect(unnamed.stdout).toContain("space-1");
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_space_create", arguments: { name: "Review" } } }, { DURE_HOME: join(fixture.home, ".dure") });
    expect(mcp.isError).toBe(false);
    expect(mcp.structuredContent).toMatchObject({ kind: "dure.client_space.create",
      space: { spaceId: "space-2", name: "Review", mounted: true } });
    expect(fixture.requests.map(({ url, body }) => ({ url, body }))).toEqual([
      { url: "/space/create", body: { name: "빌드 QA", select: false } },
      { url: "/space/create", body: { select: false } },
      { url: "/space/create", body: { name: "Review", select: true } },
    ]);
  });

  it.each([
    { spaceId: "", name: "Review", mounted: true },
    { spaceId: "  ", name: "Review", mounted: true },
    { spaceId: "space\nwrong", name: "Review", mounted: true },
    { spaceId: "space-new", name: "Review" },
    { spaceId: "space-new", name: "Other", mounted: true },
    { spaceId: "space-new", mounted: true },
    { spaceId: "space-new", desktopId: "other", name: "Review", mounted: true },
  ])("refuses an unconfirmed creation receipt without retrying (%j)", async (space) => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, space } }), ["space.create_background_v1"]);
    const result = await runCli(["client", "space", "create", "--name", "Review", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.client_space.error", action: "create",
      error: { code: "client_response_invalid" } });
    expect(fixture.requests).toHaveLength(1);
  });

  it("preserves an app refusal and does not silently retry Space creation", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: false,
      error: { code: "space_mount_timeout", message: "Space did not mount" } } }), ["space.create_background_v1"]);
    const result = await runCli(["client", "space", "create", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.client_space.error", action: "create",
      error: { code: "space_mount_timeout" } });
    expect(fixture.requests).toHaveLength(1);
  });

  it.each([
    ["--name"], ["--name", ""], ["--name", "   "], ["--name", "Bad\nname"],
    ["--name", "x".repeat(257)], ["--name", "One", "--name", "Two"],
    ["unexpected"], ["--space-id", "existing"], ["--cwd", "/tmp"], ["--yes"],
  ])("rejects invalid creation arguments before contacting the app (%j)", async (...tail) => {
    const fixture = await fixtureClient(undefined, []);
    const result = await runCli(["client", "space", "create", ...tail, "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.client_space.error", action: "create",
      error: { code: "invalid_request" } });
    expect(fixture.requests).toHaveLength(0);
  });

  it("documents creation without requiring a running app", async () => {
    const { environment } = isolatedHome();
    const result = await runCli(["client", "space", "create", "--help"], environment);
    expect(result.code, result.stderr).toBe(0);
    expect(result.stdout).toContain("dure client space create [--name NAME]");
  });
});

describe("Dure Chat failed-turn action", () => {
  it.each(["sent", "refused", "unavailable"])("runs the real CLI through the shared action handler (%s)", async (outcome) => {
    let calls = 0;
    const paneId = "pane-failed-turn";
    const remove = registerPaneActions({
      ...chatPaneActionEntry(
        { paneId, agentId: "agent-handoff", interactionSessionId: "chat-handoff" },
        { phase: "ready", reconnecting: false, activeTurn: undefined, interrupting: false, locked: false, error: undefined },
        { interrupt: async () => {}, ...(outcome === "unavailable" ? {} : { handoff: async () => {
          calls++;
          if (outcome === "refused") throw new Error("credential_reference_unavailable");
        } }) },
      ), owner: {},
    });
    try {
      const fixture = await fixtureClient(async ({ body }) => {
        let response;
        await dispatchCliPaneActionRequest({ reqId: "handoff-process", action: "pane.act", params: body }, {
          claim: async () => true, complete: async (_id, result) => { response = result; },
          isFallbackWindow: () => false, delay: async () => {},
        });
        return { status: 200, body: response };
      });
      const result = await runCli(["client", "pane", "act", paneId, "handoff", "--idempotency-key", "handoff-exact-1", "--json"], fixture.environment);
      expect(fixture.requests).toEqual([expect.objectContaining({ url: "/pane/act", body: {
        targetPanelId: paneId, actionId: "handoff", idempotencyKey: "handoff-exact-1",
      } })]);
      expect(calls).toBe(outcome === "unavailable" ? 0 : 1);
      if (outcome === "sent") {
        expect(result.code, result.stderr).toBe(0);
        expect(JSON.parse(result.stdout).pane).toMatchObject({ paneId, invoked: "handoff" });
      } else {
        expect(result.code).toBe(2);
        expect(JSON.parse(result.stderr).error.code).toBe(outcome === "refused" ? "pane_action_failed" : "pane_action_unavailable");
      }
    } finally { remove(); }
  });
});

describe("Work list commands", () => {
  const agentId = "agent-12345678aaaaaaaa";
  const conversationId = "cnv-123456789bbbbbbb";
  const row = { profile: "server", agentId, conversationId, hidden: false, unread: true, pinned: true };

  it("uses a single connected-client call, with short IDs in text and full IDs in JSON", async () => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: {
      ok: true, work: { schemaVersion: 1, operation: body.operation, rows: [{ ...row, section: body.section }] },
    } }), ["work.list_v1"]);
    const list = await runCli(["client", "work", "list"], fixture.environment);
    expect(list.code, list.stderr).toBe(0);
    expect(list.stdout).toContain("agent 12345678a · conversation 123456789");
    expect(list.stdout).not.toContain(agentId);
    expect(list.stdout).toContain("pinned");
    const move = await runCli(["client", "work", "set", "123456789", "--section", "My work", "--profile", "server", "--json"], fixture.environment);
    expect(move.code, move.stderr).toBe(0);
    expect(JSON.parse(move.stdout)).toMatchObject({ work: { rows: [{ ...row, section: "My work" }] } });
    expect(fixture.requests).toMatchObject([
      { url: "/work/list", body: { schemaVersion: 1, operation: "list" } },
      { url: "/work/list", body: { schemaVersion: 1, operation: "move", id: "123456789", profile: "server", section: "My work" } },
    ]);
  });

  it("prints the list under the app's groups, in its order, and a list without places as before", async () => {
    const at = (id, place, more = {}) => ({
      profile: "local", agentId: `agent-${id}aaaaaaaa`, hidden: false, unread: false, pinned: false, ...(place ? { place } : {}), ...more,
    });
    const answer = (rows) => ({ body }) => ({ status: 200, body: { ok: true, work: { schemaVersion: 1, operation: body.operation, rows } } });
    const lines = async (rows) => {
      const fixture = await fixtureClient(answer(rows), ["work.list_v1"]);
      const list = await runCli(["client", "work", "list"], fixture.environment);
      return { ...list, lines: list.stdout.trimEnd().split("\n").map((line) => line.replace(/agent \S+/u, "agent")) };
    };
    const one = { kind: "project", key: "project:p-one", name: "web-app" };
    const grouped = await lines([
      at("waits000", { kind: "waiting" }, { agentId: "agent-0123456789abcdef", name: "Release lead", section: "Release", unread: true }),
      at("pinned00", { kind: "pinned" }, { name: "Kept close", section: "Release", pinned: true }),
      at("release0", { kind: "section", key: "section:web-app", name: "web-app" }, { name: "Notes", section: "web-app" }),
      at("web00000", one, { name: "Web lead" }),
      at("web00001", one),
      at("web00002", { kind: "project", key: "project:p-two", name: "web-app" }, { name: "Another web" }),
      at("other000", { kind: "other" }),
      at("later000", { kind: "a_later_kind" }),
      at("proto000", { kind: "constructor" }),
      at("hidden00", { kind: "not_shown" }, { section: "Release", hidden: true }),
    ]);
    expect(grouped.code, grouped.stderr).toBe(0);
    expect(grouped.lines).toEqual([
      "Waiting for you",
      // Out of its section's group, so its row names the section.
      "  Release lead · local · agent · Release · unread",
      // Under "Pinned" a row doesn't say again that it is pinned.
      "Pinned",
      "  Kept close · local · agent · Release · read",
      // A section and a project of one name are two groups, and so are two
      // projects of one name. A row under its group's heading repeats no
      // section and says no "Ungrouped".
      "web-app",
      "  Notes · local · agent · read",
      "web-app",
      "  Web lead · local · agent · read",
      "  local · agent · read",
      "web-app",
      "  Another web · local · agent · read",
      "Other",
      "  local · agent · read",
      // A place this CLI doesn't know has no heading; its row still shows.
      "local · agent · read",
      "local · agent · read",
      "Not in the list",
      "  local · agent · Release · read · hidden",
    ]);
    // A generated ID by the first eight characters of its random part (#2924).
    expect(grouped.stdout).toContain("Release lead · local · agent 01234567 · Release");
    // An app that says no places: the rows alone, as before.
    const flat = await lines([at("first000"), at("second00", undefined, { section: "My work" })]);
    expect(flat.lines).toEqual(["local · agent · Ungrouped · read", "local · agent · My work · read"]);
    // A name is printed to the terminal: one with control characters is refused whole.
    for (const unsafe of [
      at("unsafe00", { kind: "project", key: "project:p-one", name: "web\u001b[31m" }),
      at("unsafe01", { kind: "project", key: "project\u001b[31m", name: "web-app" }),
      at("unsafe02", one, { name: "Web\u001b[31m lead" }),
    ]) {
      const refused = await lines([unsafe]);
      expect(refused.code).not.toBe(0);
      expect(refused.stdout).not.toContain("\u001b");
    }
  });

  it("does not report a different target or retry an uncertain change", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: {
      ok: true, work: { schemaVersion: 1, operation: "hide", rows: [row] },
    } }), ["work.list_v1"]);
    const wrong = await runCli(["client", "work", "set", "aaaaaaaa", "--hide", "--json"], fixture.environment);
    expect(JSON.parse(wrong.stderr)).toMatchObject({ error: { code: "client_response_invalid" } });
    expect(fixture.requests).toHaveLength(1);
  });

  it("maps one change per request and never guesses between two writes", () => {
    const parse = (...flags) => parseClientPresentationCommand(["work", "set", agentId, ...flags]);
    for (const [flag, operation] of Object.entries({
      "--pin": "pin", "--no-pin": "unpin", "--ungroup": "ungroup", "--hide": "hide",
      "--show": "restore", "--read": "read", "--unread": "unread",
    })) expect(parse(flag).body).toEqual({ schemaVersion: 1, id: agentId, operation });
    expect(() => parse("--pin", "--no-pin")).toThrow("one change");
    expect(() => parse("--section", "Build", "--read")).toThrow("one change");
  });

  it("sends nothing for a missing change or an older app", async () => {
    const fixture = await fixtureClient(undefined, []);
    const missing = await runCli(["client", "work", "set", agentId, "--json"], fixture.environment);
    expect(missing.code).toBe(2);
    const old = await runCli(["client", "work", "set", conversationId, "--read", "--json"], fixture.environment);
    expect(JSON.parse(old.stderr)).toMatchObject({ kind: "dure.client_work.error", error: { code: "client_capability_missing" } });
    expect(fixture.requests).toHaveLength(0);
  });
});

describe("Dure unopened-agent visibility CLI", () => {
  it("rejects a mismatched or non-durable receipt and never retries a refused change", async () => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: {
      ok: true, visibility: { schemaVersion: 1, agentId: "wrong-agent", placement: "unopened",
        episode: body.expectedEpisode, hidden: true, changed: true, persisted: false },
    } }));
    const result = await runCli(["client", "unopened", "hide", "exact", "--expected-episode", "0", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({ error: { code: "client_response_invalid" } });
    expect(fixture.requests).toHaveLength(1);
    const refused = await fixtureClient(() => ({ status: 200, body: { ok: false, error: { code: "visibility_observation_stale", message: "Attention changed" } } }));
    const refusal = await runCli(["client", "unopened", "hide", "exact", "--expected-episode", "0", "--json"], refused.environment);
    expect(refusal.code).toBe(2);
    expect(JSON.parse(refusal.stderr)).toMatchObject({ error: { code: "visibility_observation_stale" } });
    expect(refused.requests).toHaveLength(1);
  });
  it("inspects, hides and restores one exact agent without a runtime request", async () => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: {
      ok: true, visibility: { schemaVersion: 1, agentId: body.agentId, placement: "unopened",
        episode: 7, hidden: body.operation === "hide", changed: body.operation !== "get", persisted: true },
    } }));
    for (const operation of ["get", "hide", "restore"]) {
      const args = ["client", "unopened", operation, "agent-exact", ...(operation === "get" ? [] : ["--expected-episode", "7"]), "--json"];
      const result = await runCli(args, fixture.environment);
      expect(result).toMatchObject({ code: 0, stderr: "" });
      expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.client_unopened.visibility", action: operation,
        visibility: { agentId: "agent-exact", hidden: operation === "hide", persisted: true } });
      expect(fixture.requests.at(-1)).toMatchObject({ url: "/agents/unopened/visibility", body: {
        schemaVersion: 1, operation, agentId: "agent-exact", ...(operation === "get" ? {} : { expectedEpisode: 7 }),
      } });
    }
    expect(fixture.requests).toHaveLength(3);
  });

  it("refuses missing/stale-protocol input and older apps without sending requests", async () => {
    const fixture = await fixtureClient(undefined, []);
    for (const tail of [["hide", "agent-exact"], ["restore", "agent-exact", "--expected-episode", "-1"],
      ["hide", "agent-exact", "--expected-episode", "1.5"], ["get", "agent-exact", "--expected-episode", "7"]]) {
      expect((await runCli(["client", "unopened", ...tail, "--json"], fixture.environment)).code).toBe(2);
    }
    const result = await runCli(["client", "unopened", "get", "agent-exact", "--json"], fixture.environment);
    expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.client_unopened.error", error: { code: "client_capability_missing" } });
    expect(fixture.requests).toHaveLength(0);
  });
});

describe("Dure connected-client SSH host registration", () => {
  const host = { id: "host-ec2", name: "ec2-106", host: "example.test", port: 22, user: "ec2-user", auth: "key", keyPath: "~/.ssh/key.pem" };
  const registration = { host, created: true, persisted: true };

  it("registers a config alias through authenticated app control and returns its host ID", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }), ["ssh_hosts.add_v1"]);
    const result = await runCli(["client", "host", "add", "ec2-106", "--json"], fixture.environment);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.client_host.add", registration });
    expect(fixture.requests).toEqual([expect.objectContaining({
      url: "/ssh/hosts/add", authorization: "Bearer client-control-token",
      body: { sshConfigAlias: "ec2-106" },
    })]);
  });

  it("registers an explicit SSH destination and identity file without creating a pane", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }), ["ssh_hosts.add_v1"]);
    const result = await runCli(["client", "host", "add", "--hostname", "example.test", "--user", "ec2-user",
      "--port", "2222", "--identity-file", "~/.ssh/key.pem", "--name", "ec2-106", "--json"], fixture.environment);
    expect(result.code).toBe(0);
    expect(fixture.requests).toEqual([expect.objectContaining({ url: "/ssh/hosts/add",
      body: { host: "example.test", user: "ec2-user", port: 2222, keyPath: "~/.ssh/key.pem", name: "ec2-106" } })]);
  });

  it("rejects ambiguous or malformed registration before mutation and checks app support", async () => {
    const fixture = await fixtureClient(undefined, ["ssh_hosts.add_v1"]);
    for (const tail of [[], ["alias", "--hostname", "example.test", "--user", "u"],
      ["--hostname", "example.test"], ["--hostname", "example.test", "--user", "u", "--port", "65536"],
      ["alias", "--identity-file", "/key"], ["alias", "--password", "secret"]]) {
      const result = await runCli(["client", "host", "add", ...tail, "--json"], fixture.environment);
      expect(result.code).toBe(2);
      expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.client_host.error", error: { code: "invalid_request" } });
    }
    expect(fixture.requests).toHaveLength(0);
    const old = await fixtureClient(undefined, []);
    const result = await runCli(["client", "host", "add", "ec2-106", "--json"], old.environment);
    expect(JSON.parse(result.stderr)).toMatchObject({ error: { code: "client_capability_missing" } });
    expect(old.requests).toHaveLength(0);
  });

  it("resolves an identity file against the invoking CLI directory", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }), ["ssh_hosts.add_v1"]);
    const keyPath = "./keys/EC2 key.pem";
    const result = await runCli(["client", "host", "add", "--hostname", "example.test", "--user", "ec2-user",
      "--identity-file", keyPath, "--json"], fixture.environment);
    expect(result.code).toBe(0);
    expect(fixture.requests[0].body.keyPath).toBe(resolve(keyPath));
  });

  it("reports what key the server showed and what the person does about it", async () => {
    const trust = { state: "unknown", fingerprint: "SHA256:shown", keyType: "ssh-ed25519",
      command: "ssh -o StrictHostKeyChecking=ask -- example.test",
      advice: "example.test has no enrolled known_hosts key. Connect once with `ssh -o StrictHostKeyChecking=ask -- example.test`, check and accept its host key, then try again.",
      refusal: { name: "example.test", jumpHost: false, reason: "unknown", connect: "ssh -o StrictHostKeyChecking=ask -- example.test" } };
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration: { ...registration, trust } } }), ["ssh_hosts.add_v1"]);
    const json = await runCli(["client", "host", "add", "ec2-106", "--json"], fixture.environment);
    expect(JSON.parse(json.stdout).registration.trust).toEqual(trust);
    const text = await runCli(["client", "host", "add", "ec2-106"], fixture.environment);
    expect(text.stdout).toBe(["✓ SSH host registered → ec2-106 (host-ec2)",
      `  Host key unknown (ssh-ed25519 SHA256:shown): ${trust.advice}`,
      "  Ask the person to do this. A fingerprint Dure printed is never taken from --fingerprint.", ""].join("\n"));
  });

  it("says when the key waits for the person on a card in the app, or they declined it", async () => {
    const unknown = { state: "unknown", fingerprint: "SHA256:shown", keyType: "ssh-ed25519", command: "ssh -- example.test",
      advice: "example.test has no enrolled known_hosts key.", refusal: { name: "example.test", jumpHost: false, reason: "unknown", connect: "ssh -- example.test" } };
    for (const [ask, line] of [
      [{ state: "waiting", since: "2026-12-14T10:00:00Z" },
        "  A card in the Dure app asks the person to accept or decline this key. dure client host key with this host's ID and --wait waits for the answer."],
      [{ state: "declined", since: "2026-12-14T10:00:00Z" },
        "  The person declined this key in the Dure app. Only they can ask again, from the host's row."],
      // An answer this CLI can't read stays the person's command.
      [{ state: "accepted" }, "  Ask the person to do this. A fingerprint Dure printed is never taken from --fingerprint."],
    ]) {
      const trust = { ...unknown, ask };
      const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration: { ...registration, trust } } }), ["ssh_hosts.add_v1"]);
      const json = await runCli(["client", "host", "add", "ec2-106", "--json"], fixture.environment);
      expect(json.code).toBe(0);
      expect(JSON.parse(json.stdout).registration.trust.ask).toEqual(ask);
      const text = await runCli(["client", "host", "add", "ec2-106"], fixture.environment);
      expect(text.stdout).toBe(["✓ SSH host registered → ec2-106 (host-ec2)",
        `  Host key unknown (ssh-ed25519 SHA256:shown): ${unknown.advice}`, line, ""].join("\n"));
    }
  });

  const FINGERPRINT = `SHA256:${"k".repeat(43)}`;
  const KEY_FEATURES = { "ssh_hosts.add_v1": ["key_check_v1", "given_fingerprint_v1", "key_v1"] };
  const known = { state: "known", fingerprint: FINGERPRINT, keyType: "ssh-ed25519" };
  const given = (outcome, advice) => ({ fingerprint: FINGERPRINT, outcome, advice });

  it("passes a fingerprint only to an app that takes one, and says what became of it", async () => {
    const old = await fixtureClient(undefined, ["ssh_hosts.add_v1"]);
    const refused = await runCli(["client", "host", "add", "ec2-106", "--fingerprint", FINGERPRINT, "--json"], old.environment);
    expect(refused.code).toBe(2);
    expect(JSON.parse(refused.stderr).error).toMatchObject({ code: "client_capability_missing",
      message: "Update the running Dure app; it can't take a host key fingerprint." });
    expect(old.requests).toHaveLength(0);

    const trust = { ...known, given: { ...given("accepted", "Dure trusts this key for example.test now."), at: "2026-12-14T10:00:00Z" } };
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration: { ...registration, trust } } }),
      ["ssh_hosts.add_v1"], KEY_FEATURES);
    const json = await runCli(["client", "host", "add", "ec2-106", "--fingerprint", FINGERPRINT, "--json"], fixture.environment);
    expect(json.code).toBe(0);
    expect(fixture.requests[0].body).toEqual({ sshConfigAlias: "ec2-106", fingerprint: FINGERPRINT });
    expect(JSON.parse(json.stdout).registration.trust).toEqual(trust);
    const text = await runCli(["client", "host", "add", "ec2-106", "--fingerprint", FINGERPRINT], fixture.environment);
    expect(text.stdout).toBe(["✓ SSH host registered → ec2-106 (host-ec2)",
      `  Its host key is trusted (ssh-ed25519 ${FINGERPRINT}).`,
      "✓ --fingerprint accepted: Dure trusts this key for example.test now.", ""].join("\n"));
  });

  it("exits 1 when a fingerprint was not taken, also when the app said nothing of it", async () => {
    const unknown = { state: "unknown", fingerprint: `SHA256:${"s".repeat(43)}`, keyType: "ssh-ed25519", command: "ssh -- example.test",
      advice: "example.test has no enrolled known_hosts key.", refusal: { name: "example.test", jumpHost: false, reason: "unknown", connect: "ssh -- example.test" } };
    for (const [trust, outcome] of [
      [{ ...unknown, given: given("mismatch", "example.test showed a key whose fingerprint is not the one given, so nothing was trusted.") }, "mismatch"],
      [{ ...unknown, given: given("shownBefore", "Dure printed that fingerprint for example.test before it was given.") }, "shownBefore"],
      [unknown, "refused"],
    ]) {
      const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration: { ...registration, trust } } }),
        ["ssh_hosts.add_v1"], KEY_FEATURES);
      const result = await runCli(["client", "host", "add", "ec2-106", "--fingerprint", FINGERPRINT, "--json"], fixture.environment);
      expect(result.code).toBe(1);
      expect(JSON.parse(result.stdout).registration).toMatchObject({ created: true, trust: { state: "unknown", given: { fingerprint: FINGERPRINT, outcome } } });
      const text = await runCli(["client", "host", "add", "ec2-106", "--fingerprint", FINGERPRINT], fixture.environment);
      expect(text.code).toBe(1);
      expect(text.stdout).toContain(`✗ --fingerprint ${outcome}: `);
    }
  });

  it("refuses a fingerprint that is not SHA256 as ssh-keygen prints it, before asking the app", async () => {
    const fixture = await fixtureClient(undefined, ["ssh_hosts.add_v1"], KEY_FEATURES);
    for (const fingerprint of ["MD5:12:34", `${FINGERPRINT}=`, FINGERPRINT.slice(0, -1), `sha256:${"k".repeat(43)}`]) {
      const result = await runCli(["client", "host", "add", "ec2-106", "--fingerprint", fingerprint, "--json"], fixture.environment);
      expect(result.code).toBe(2);
      expect(JSON.parse(result.stderr).error.code).toBe("invalid_request");
    }
    expect(fixture.requests).toHaveLength(0);
  });

  it("checks a registered host's key again with host key", async () => {
    const old = await fixtureClient(undefined, ["ssh_hosts.add_v1"]);
    const refused = await runCli(["client", "host", "key", "host-ec2", "--json"], old.environment);
    expect(JSON.parse(refused.stderr).error).toMatchObject({ code: "client_capability_missing",
      message: "Update the running Dure app; it can't check a registered host's key." });

    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, host, trust: known } }), ["ssh_hosts.add_v1"], KEY_FEATURES);
    const json = await runCli(["client", "host", "key", "host-ec2", "--json"], fixture.environment);
    expect(json.code).toBe(0);
    expect(fixture.requests[0]).toMatchObject({ url: "/ssh/hosts/key", body: { hostId: "host-ec2" } });
    expect(JSON.parse(json.stdout)).toMatchObject({ kind: "dure.client_host.key", host: { id: "host-ec2" }, trust: known });
    const text = await runCli(["client", "host", "key", "host-ec2"], fixture.environment);
    expect(text.stdout).toBe(["SSH host ec2-106 (host-ec2):", `  Its host key is trusted (ssh-ed25519 ${FINGERPRINT}).`, ""].join("\n"));
    await runCli(["client", "host", "key", "host-ec2", "--fingerprint", FINGERPRINT], fixture.environment);
    expect(fixture.requests.at(-1).body).toEqual({ hostId: "host-ec2", fingerprint: FINGERPRINT });

    const other = await fixtureClient(() => ({ status: 200, body: { ok: true, host: { ...host, id: "host-other" }, trust: known } }),
      ["ssh_hosts.add_v1"], KEY_FEATURES);
    const wrong = await runCli(["client", "host", "key", "host-ec2", "--json"], other.environment);
    expect(JSON.parse(wrong.stderr).error.code).toBe("client_response_invalid");
  });

  const WAIT_FEATURES = { "ssh_hosts.add_v1": ["key_check_v1", "given_fingerprint_v1", "key_v1", "key_wait_v1"] };
  const SHOWN = `SHA256:${"s".repeat(43)}`;
  const waiting = { name: "example.test", keyType: "ssh-ed25519", fingerprint: SHOWN, state: "waiting", since: "2026-12-15T03:00:00Z" };
  const line = { name: "example.test", keyType: "ssh-ed25519", fingerprint: SHOWN, via: "app", at: "2026-12-15T03:01:00Z" };
  const answers = (...bodies) => () => ({ status: 200,
    body: { ok: true, hostId: "host-ec2", ...(bodies.length > 1 ? bodies.shift() : bodies[0]) } });

  it("waits on the app's card for the person's answer, reading it without connecting to the server", async () => {
    const old = await fixtureClient(undefined, ["ssh_hosts.add_v1"], KEY_FEATURES);
    const refused = await runCli(["client", "host", "key", "host-ec2", "--wait", "--json"], old.environment);
    expect(JSON.parse(refused.stderr).error).toMatchObject({ code: "client_capability_missing",
      message: "Update the running Dure app; it can't wait for the answer about a host's key." });
    expect(old.requests).toHaveLength(0);

    const card = () => fixtureClient(answers({ ask: waiting, accepted: [] }, { ask: waiting, accepted: [] },
      { ask: null, accepted: [line] }), ["ssh_hosts.add_v1"], WAIT_FEATURES);
    const fixture = await card();
    const json = await runCli(["client", "host", "key", "host-ec2", "--wait", "--json"], fixture.environment);
    expect(json.code).toBe(0);
    // Once it sees the card, the wait follows it by its name.
    expect(fixture.requests.map(({ url, body }) => ({ url, body }))).toEqual([
      { url: "/ssh/hosts/key/ask", body: { hostId: "host-ec2" } },
      ...Array(2).fill({ url: "/ssh/hosts/key/ask", body: { hostId: "host-ec2", name: "example.test" } })]);
    expect(JSON.parse(json.stdout)).toMatchObject({ kind: "dure.client_host.key_wait", host: { id: "host-ec2" },
      wait: { outcome: "accepted", key: line } });
    const text = await runCli(["client", "host", "key", "host-ec2", "--wait"], (await card()).environment);
    expect(text.stdout).toBe(`✓ The person accepted ssh-ed25519 ${SHOWN} for SSH host host-ec2 in the Dure app.\n`);
  }, 20_000);

  it("exits 0 for a key Dure trusts, 1 for a decline or a card gone without one, and 124 while it waits", async () => {
    const declined = { ...waiting, state: "declined" };
    for (const [bodies, code, outcome, said] of [
      [[{ ask: null, accepted: [{ ...line, via: "fingerprint" }] }], 0, "trusted",
        `✓ No card waits for SSH host host-ec2: Dure holds ssh-ed25519 ${SHOWN} for it, taken from --fingerprint at 2026-12-15T03:01:00Z. dure client host key host-ec2 checks that its server still shows it.`],
      [[{ ask: declined, accepted: [line] }], 1, "declined",
        `✗ The person declined ssh-ed25519 ${SHOWN} for SSH host host-ec2 in the Dure app. Only they can ask again, from the host's row.`],
      [[{ ask: null, accepted: [] }], 1, "none",
        "✗ No card waits for SSH host host-ec2, and Dure has accepted no key for it. dure client host key host-ec2 checks its key; an unknown one asks the person on a card."],
      [[{ ask: waiting, accepted: [] }, { ask: null, accepted: [{ ...line, fingerprint: FINGERPRINT }] }], 1, "ended",
        "✗ The card for SSH host host-ec2 closed without Dure accepting the key: the host was removed or now dials another address, or a later check found its key trusted or changed. dure client host key host-ec2 checks it again."],
      // Once the card is gone, the key seen on it and on file is the
      // person's answer, whatever decline stands beside it.
      [[{ ask: waiting, accepted: [] }, { ask: { ...declined, fingerprint: FINGERPRINT }, accepted: [line] }], 0, "accepted",
        `✓ The person accepted ssh-ed25519 ${SHOWN} for SSH host host-ec2 in the Dure app.`],
    ]) {
      const json = await fixtureClient(answers(...bodies), ["ssh_hosts.add_v1"], WAIT_FEATURES);
      const result = await runCli(["client", "host", "key", "host-ec2", "--wait", "--json"], json.environment);
      expect([result.code, JSON.parse(result.stdout).wait.outcome]).toEqual([code, outcome]);
      const text = await fixtureClient(answers(...bodies), ["ssh_hosts.add_v1"], WAIT_FEATURES);
      expect(await runCli(["client", "host", "key", "host-ec2", "--wait"], text.environment)).toMatchObject({ code, stdout: `${said}\n` });
    }
    const still = await fixtureClient(answers({ ask: waiting, accepted: [] }), ["ssh_hosts.add_v1"], WAIT_FEATURES);
    const once = await runCli(["client", "host", "key", "host-ec2", "--wait", "--timeout", "0", "--json"], still.environment);
    expect(once.code).toBe(124);
    expect(JSON.parse(once.stdout).wait).toMatchObject({ outcome: "timedOut", ask: waiting });
    expect(still.requests).toHaveLength(1);
    const text = await runCli(["client", "host", "key", "host-ec2", "--wait", "--timeout", "0"], still.environment);
    expect(text.stdout).toBe(`… The card for SSH host host-ec2 still waits after 0 s (ssh-ed25519 ${SHOWN}). Run this again to keep waiting.\n`);
  }, 30_000);

  it("ends at its own time when the app is too busy to answer, and stops on what the app refuses", async () => {
    const busy = await fixtureClient(async () => {
      await new Promise((settle) => setTimeout(settle, 7_000));
      return { status: 200, body: { ok: true, hostId: "host-ec2", ask: null, accepted: [] } };
    }, ["ssh_hosts.add_v1"], WAIT_FEATURES);
    const late = await runCli(["client", "host", "key", "host-ec2", "--wait", "--timeout", "1"], busy.environment);
    expect(late.code).toBe(124);
    expect(late.stdout).toMatch(/^… The Dure app did not answer about SSH host host-ec2's card within \d+ s\. Run this again to keep waiting\.\n$/);
    const unreadable = await fixtureClient(() => ({ status: 409,
      body: { ok: false, error: { code: "ssh_host_key_asks_unreadable", message: "Dure's SSH key asks can't be read" } } }),
    ["ssh_hosts.add_v1"], WAIT_FEATURES);
    const refused = await runCli(["client", "host", "key", "host-ec2", "--wait", "--json"], unreadable.environment);
    expect([refused.code, JSON.parse(refused.stderr).error.code]).toEqual([2, "ssh_host_key_asks_unreadable"]);
  }, 20_000);

  it("reads the answers the app's Rust side makes", async () => {
    const vector = JSON.parse(readFileSync(new URL("../src-tauri/testdata/ssh-host-key-answer-v1.json", import.meta.url), "utf8"));
    const fixture = await fixtureClient(answers(...vector.answers.map((answer) => ({ ...answer, hostId: vector.hostId }))),
      ["ssh_hosts.add_v1"], WAIT_FEATURES);
    const result = await runCli(["client", "host", "key", vector.hostId, "--wait", "--json"], fixture.environment);
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout).wait).toMatchObject({ outcome: "accepted", key: vector.answers[1].accepted[0] });
    expect(fixture.requests.at(-1).body).toEqual({ hostId: vector.hostId, name: vector.answers[0].ask.name });
  }, 20_000);

  it("refuses a wait it can't do or an answer it can't read, before taking it for no card", async () => {
    const fixture = await fixtureClient(answers({ ask: { ...waiting, state: "accepted" }, accepted: [] }), ["ssh_hosts.add_v1"], WAIT_FEATURES);
    for (const tail of [["--wait", "--fingerprint", FINGERPRINT], ["--timeout", "5"], ["--wait", "--timeout", "-1"],
      ["--wait", "--timeout", "1.5"], ["--wait", "--timeout", "86401"], ["--wait", "--wait"]]) {
      const result = await runCli(["client", "host", "key", "host-ec2", ...tail, "--json"], fixture.environment);
      expect([result.code, JSON.parse(result.stderr).error.code], tail.join(" ")).toEqual([2, "invalid_request"]);
    }
    expect(fixture.requests).toHaveLength(0);
    const unread = await runCli(["client", "host", "key", "host-ec2", "--wait", "--json"], fixture.environment);
    expect(JSON.parse(unread.stderr).error.code).toBe("client_response_invalid");
    const other = await fixtureClient(() => ({ status: 200, body: { ok: true, hostId: "host-other", ask: null, accepted: [] } }),
      ["ssh_hosts.add_v1"], WAIT_FEATURES);
    const wrong = await runCli(["client", "host", "key", "host-ec2", "--wait", "--json"], other.environment);
    expect(JSON.parse(wrong.stderr).error.code).toBe("client_response_invalid");
  });

  it("follows the card to the key the server showed next, and counts no line while a card waits", () => {
    const next = { ...waiting, fingerprint: FINGERPRINT };
    const seen = new Set([SHOWN, FINGERPRINT]);
    // A line the card can't read back is taken out again before it ends.
    expect(keyWaitOutcome({ ask: next, accepted: [line] }, seen)).toBeNull();
    expect(keyWaitOutcome({ ask: null, accepted: [{ ...line, fingerprint: FINGERPRINT }] }, seen))
      .toEqual({ outcome: "accepted", key: { ...line, fingerprint: FINGERPRINT } });
  });

  it("names the Session it runs in as the one that asked, to an app that takes it", async () => {
    const ASKED_FEATURES = { "ssh_hosts.add_v1": [...WAIT_FEATURES["ssh_hosts.add_v1"], "asked_by_v1"] };
    const fixture = await fixtureClient((request) => request.url === "/ssh/hosts/add"
      ? { status: 200, body: { ok: true, registration } }
      : request.url === "/ssh/hosts/key/ask"
        ? { status: 200, body: { ok: true, hostId: "host-ec2", ask: null, accepted: [] } }
        : { status: 200, body: { ok: true, host, trust: known } }, ["ssh_hosts.add_v1"], ASKED_FEATURES);
    const environment = { ...fixture.environment, HMUX_SESSION_ID: "session-asker" };
    await runCli(["client", "host", "add", "ec2-106", "--json"], environment);
    await runCli(["client", "host", "key", "host-ec2", "--json"], environment);
    await runCli(["client", "host", "key", "host-ec2", "--wait", "--json"], environment);
    expect(fixture.requests.map(({ body }) => body.askerSessionId)).toEqual(["session-asker", "session-asker", undefined]);
    // An app without the feature would refuse a field it doesn't know.
    const old = await fixtureClient(() => ({ status: 200, body: { ok: true, host, trust: known } }), ["ssh_hosts.add_v1"], WAIT_FEATURES);
    await runCli(["client", "host", "key", "host-ec2", "--json"], { ...old.environment, HMUX_SESSION_ID: "session-asker" });
    expect(old.requests[0].body).toEqual({ hostId: "host-ec2" });
  });

  it("lists a host's ports, and forwards or stops one, through an app that can", async () => {
    const old = await fixtureClient(undefined, ["ssh_hosts.add_v1"], KEY_FEATURES);
    const refused = await runCli(["client", "host", "ports", "host-ec2", "--json"], old.environment);
    expect(JSON.parse(refused.stderr).error).toMatchObject({ code: "client_capability_missing",
      message: "Update the running Dure app; it can't list or forward a host's ports." });
    expect(old.requests).toHaveLength(0);

    const ports = [
      { port: 3000, listening: true, process: "node", forward: { remotePort: 3000, localPort: 3001, url: "http://localhost:3001/" } },
      { port: 8000, listening: true, process: "python3", forward: { remotePort: 8000, localPort: 8000, url: "http://localhost:8000/",
        failure: { code: "hmux_ssh_forward_unanswered", message: "nothing on the Host answers at 127.0.0.1:8000" } } },
      { port: 8501, listening: false, forward: { remotePort: 8501, localPort: 8501, url: "http://localhost:8501/" } },
      { port: 9229, listening: true, process: "node" },
    ];
    const answer = (body) => ({ ok: true, host: { id: "host-ec2", name: "ec2" }, ports,
      ...(body.forward && { forwarded: { remotePort: body.forward, localPort: body.forward, url: `http://localhost:${body.forward}/` } }),
      ...(body.stop && { stopped: { remotePort: body.stop, forwarded: body.stop !== 7 } }) });
    const fixture = await fixtureClient((request) => ({ status: 200, body: answer(request.body) }),
      ["ssh_hosts.add_v1"], { "ssh_hosts.add_v1": [...KEY_FEATURES["ssh_hosts.add_v1"], "ports_v1"] });
    const json = await runCli(["client", "host", "ports", "host-ec2", "--json"], fixture.environment);
    expect(json.code).toBe(0);
    expect(fixture.requests[0]).toMatchObject({ url: "/ssh/hosts/ports", body: { hostId: "host-ec2" } });
    expect(JSON.parse(json.stdout)).toMatchObject({ kind: "dure.client_host.ports", host: { id: "host-ec2" }, ports });
    const text = await runCli(["client", "host", "ports", "host-ec2"], fixture.environment);
    expect(text.stdout).toBe(["Ports on SSH host ec2 (host-ec2):",
      "   3000  node               → http://localhost:3001/",
      "   8000  python3            http://localhost:8000/",
      "         The last connection failed: nothing on the Host answers at 127.0.0.1:8000",
      "   8501  not listening now  http://localhost:8501/",
      "   9229  node",
      ""].join("\n"));

    const forwarded = await runCli(["client", "host", "ports", "host-ec2", "--forward", "9229"], fixture.environment);
    expect(fixture.requests.at(-1).body).toEqual({ hostId: "host-ec2", forward: 9229 });
    expect(forwarded.stdout).toContain("✓ Forwarded port 9229 to http://localhost:9229/; it opens again at every launch until --stop 9229.");
    const stopped = await runCli(["client", "host", "ports", "host-ec2", "--stop", "8000"], fixture.environment);
    expect(fixture.requests.at(-1).body).toEqual({ hostId: "host-ec2", stop: 8000 });
    expect(stopped.stdout).toContain("✓ Stopped forwarding port 8000.");
    const none = await runCli(["client", "host", "ports", "host-ec2", "--stop", "7"], fixture.environment);
    expect(none.stdout).toContain("Port 7 was not forwarded; nothing to stop.");

    // Ports asks about no key, so it names no asker, even in a Session.
    const asking = await fixtureClient((request) => ({ status: 200, body: answer(request.body) }),
      ["ssh_hosts.add_v1"], { "ssh_hosts.add_v1": [...KEY_FEATURES["ssh_hosts.add_v1"], "asked_by_v1", "ports_v1"] });
    const inSession = await runCli(["client", "host", "ports", "host-ec2", "--forward", "9229", "--json"],
      { ...asking.environment, HMUX_SESSION_ID: "session-asker" });
    expect(inSession.code).toBe(0);
    expect(asking.requests[0].body).toEqual({ hostId: "host-ec2", forward: 9229 });
  });

  it("exits 1 when only the listing failed, and refuses ports out of range before asking the app", async () => {
    const features = { "ssh_hosts.add_v1": ["ports_v1"] };
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, host: { id: "host-ec2", name: "ec2" },
      ports: [], listError: "the Host has neither awk nor lsof" } }), ["ssh_hosts.add_v1"], features);
    const failed = await runCli(["client", "host", "ports", "host-ec2"], fixture.environment);
    expect(failed.code).toBe(1);
    expect(failed.stdout).toBe(["Ports on SSH host ec2 (host-ec2):", "  Dure couldn't read the ports: the Host has neither awk nor lsof", ""].join("\n"));
    const asked = fixture.requests.length;
    for (const args of [["--forward", "0"], ["--stop", "70000"], ["--forward", "80", "--stop", "80"], ["--forward", "eighty"]]) {
      const result = await runCli(["client", "host", "ports", "host-ec2", ...args, "--json"], fixture.environment);
      expect(result.code).toBe(2);
      expect(JSON.parse(result.stderr).error.code).toBe("invalid_request");
    }
    expect(fixture.requests).toHaveLength(asked);

    const other = await fixtureClient(() => ({ status: 200, body: { ok: true, host: { id: "host-ec2" },
      ports: [{ port: 3000, listening: "yes" }] } }), ["ssh_hosts.add_v1"], features);
    const invalid = await runCli(["client", "host", "ports", "host-ec2", "--json"], other.environment);
    expect(JSON.parse(invalid.stderr).error.code).toBe("client_response_invalid");
  });

  it("checks the app's answer about ports, and prints what a host sent without hidden marks", async () => {
    const features = { "ssh_hosts.add_v1": ["ports_v1"] };
    const hostEc2 = { id: "host-ec2", name: "ec2" };
    const row = { port: 3000, listening: true, process: "node",
      forward: { remotePort: 3000, localPort: 3001, url: "http://localhost:3001/" } };
    for (const [args, body] of [
      [[], { ok: true, host: hostEc2, ports: [row, row] }],
      [[], { ok: true, host: hostEc2, ports: [{ ...row, forward: { ...row.forward, url: "file:///etc/passwd" } }] }],
      [[], { ok: true, host: hostEc2, ports: [{ ...row, forward: { ...row.forward, remotePort: 8000 } }] }],
      [[], { ok: true, host: { id: "host-ec2", name: 7 }, ports: [] }],
      [["--forward", "3000"], { ok: true, host: hostEc2, ports: [row], forwarded: { remotePort: 3000, localPort: 3001 } }],
      [["--stop", "3000"], { ok: true, host: hostEc2, ports: [], stopped: { remotePort: 3000, forwarded: "no" } }],
    ]) {
      const fixture = await fixtureClient(() => ({ status: 200, body }), ["ssh_hosts.add_v1"], features);
      const result = await runCli(["client", "host", "ports", "host-ec2", ...args, "--json"], fixture.environment);
      expect(result.code).toBe(2);
      expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.client_host.error", error: { code: "client_response_invalid" } });
    }

    const unread = await fixtureClient(() => ({ status: 200, body: { ok: true, host: hostEc2,
      ports: [{ port: 3000, process: "no\u202Ede\u200b\u061C\u00AD", forward: row.forward, extra: "dropped" }],
      listError: "ls\u202Eof\u2028 missing" } }), ["ssh_hosts.add_v1"], features);
    const json = await runCli(["client", "host", "ports", "host-ec2", "--json"], unread.environment);
    expect(json.code).toBe(1);
    expect(JSON.parse(json.stdout).ports).toEqual([{ port: 3000, process: "no\u202Ede\u200b\u061C\u00AD", forward: row.forward }]);
    const text = await runCli(["client", "host", "ports", "host-ec2"], unread.environment);
    expect(text.stdout).toBe(["Ports on SSH host ec2 (host-ec2):", "  Dure couldn't read the ports: lsof  missing",
      "   3000  node               → http://localhost:3001/", ""].join("\n"));

    const kept = await fixtureClient(() => ({ status: 200, body: { ok: true, host: hostEc2, ports: [{ port: 3000, forward: row.forward }],
      listError: "the Host has neither awk nor lsof", forwarded: row.forward } }), ["ssh_hosts.add_v1"], features);
    const keptAgain = await runCli(["client", "host", "ports", "host-ec2", "--forward", "3000"], kept.environment);
    expect(keptAgain.code).toBe(0);
    expect(keptAgain.stdout).toContain("✓ Forwarded port 3000 to http://localhost:3001/;");
    const blank = await fixtureClient(() => ({ status: 200, body: { ok: true, host: hostEc2, ports: [], listError: " " } }),
      ["ssh_hosts.add_v1"], features);
    expect(JSON.parse((await runCli(["client", "host", "ports", "host-ec2", "--json"], blank.environment)).stderr).error.code)
      .toBe("client_response_invalid");

    const refused = await fixtureClient(() => ({ status: 200, body: { ok: false,
      error: { code: "ssh_host_port_not_listening", message: "Nothing of yours listens on port 5432 there now; start it, then forward it" } } }),
    ["ssh_hosts.add_v1"], features);
    const notListening = await runCli(["client", "host", "ports", "host-ec2", "--forward", "5432", "--json"], refused.environment);
    expect(notListening.code).toBe(2);
    expect(JSON.parse(notListening.stderr)).toMatchObject({ kind: "dure.client_host.error", action: "ports",
      error: { code: "ssh_host_port_not_listening" } });
  });

  it("says the key is unchecked when the app sent no key check", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }), ["ssh_hosts.add_v1"]);
    const result = await runCli(["client", "host", "add", "ec2-106", "--json"], fixture.environment);
    expect(JSON.parse(result.stdout).registration.trust).toEqual({ state: "unchecked",
      advice: "This Dure app does not check a host's key when it adds it; update it.", detail: null });
  });

  it("quotes what a route printed apart from Dure's own words", async () => {
    const trust = { state: "unchecked", advice: "db.lab could not be reached, so its host key was not read.",
      detail: "handshake: timeout (ProxyJump bastion: Permission denied (publickey).\u001b[2J)" };
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration: { ...registration, trust } } }), ["ssh_hosts.add_v1"]);
    const text = await runCli(["client", "host", "add", "ec2-106"], fixture.environment);
    expect(text.stdout).toBe(["✓ SSH host registered → ec2-106 (host-ec2)",
      `  Host key unchecked: ${trust.advice}`,
      '  The route said: "handshake: timeout (ProxyJump bastion: Permission denied (publickey). [2J)"', ""].join("\n"));
  });

  it("says the app keeps the host list when no app is running", async () => {
    const fixture = isolatedHome();
    const result = await runCli(["client", "host", "add", "ec2-106", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    const { error } = JSON.parse(result.stderr);
    expect(error.code).toBe("client_unavailable");
    expect(error.message).toContain("Dure keeps SSH hosts in its desktop app: open the Dure app on this computer");
    expect(error.message).not.toContain("inspect the original delivery");
  });

  it("says to open the app when it runs without the window that keeps the list", async () => {
    const fixture = await fixtureClient(() => ({ status: 503,
      body: { ok: false, error: { code: "frontend_unavailable", message: "Dure window main is unavailable" } } }), ["ssh_hosts.add_v1"]);
    const result = await runCli(["client", "host", "add", "ec2-106", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error).toMatchObject({ code: "frontend_unavailable",
      message: expect.stringMatching(/^Dure window main is unavailable\. Dure keeps SSH hosts in its desktop app/) });
  });

  it("does not report an unpersisted host as registered", async () => {
    const fixture = await fixtureClient(() => ({ status: 200,
      body: { ok: true, registration: { ...registration, persisted: false } } }), ["ssh_hosts.add_v1"]);
    const result = await runCli(["client", "host", "add", "ec2-106", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({ error: { code: "client_response_invalid" } });
    expect(fixture.requests).toHaveLength(1);
  });
});

describe("Dure connected-client project registration", () => {
  const registration = { project: { id: "proj-one", name: "plain", path: "/plain", kind: "local", isRepo: false },
    spaceId: "space-1", hostId: "local", scope: "app", persisted: true };

  it("shares the CLI/MCP registration transaction and exact Space selection", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }));
    terminalSpaces(fixture);
    const result = await runCli(["client", "project", "add", "./plain", "--space", "Selected", "--json"], fixture.environment);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.client_project.add", registration });
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_project_add", arguments: { path: "./plain", space: "Selected" },
    } }, { DURE_HOME: join(fixture.home, ".dure"), DURE_BACKEND_PROFILE: "runtime-backend" });
    expect(mcp.isError).toBe(false);
    expect(mcp.structuredContent).toEqual(JSON.parse(result.stdout));
    expect(fixture.requests).toHaveLength(2);
    expect(fixture.requests[0]).toEqual(fixture.requests[1]);
    expect(fixture.requests[0]).toMatchObject({ url: "/project/add", body: { path: join(process.cwd(), "plain"), spaceId: "space-1", hostId: "local" } });
  });

  it("defaults to local cwd and leaves unknown invoking Space to the app", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }));
    const result = await runCli(["client", "project", "add", "--json"], fixture.environment);
    expect(result.code).toBe(0);
    expect(fixture.requests[0].body).toEqual({ hostId: "local", path: process.cwd() });
  });

  it("uses the invoking pane's Space through the shared selector", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }));
    terminalSpaces(fixture);
    const environment = { ...fixture.environment, HMUX_SESSION_ID: "source-1", HMUX_WORKSPACE_ID: "native-source" };
    expect((await runCli(["client", "project", "add", "/plain", "--json"], environment)).code).toBe(0);
    expect(fixture.requests[0].body.spaceId).toBe("space-1");
  });

  it("preserves remote paths and exact IDs without a saved projection", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }));
    const result = await runCli(["client", "project", "add", "C:\\Work\\plain", "--host", "ssh-1", "--space-id", "space-1", "--json"], fixture.environment);
    expect(result.code).toBe(0);
    expect(fixture.requests[0].body).toEqual({ hostId: "ssh-1", path: "C:\\Work\\plain", spaceId: "space-1" });
  });

  it.each([
    ["--host", "ssh-1"],
    ["--space", "A", "--space-id", "B"],
    ["--backend", "remote"],
  ])("refuses incomplete or conflicting input without registration: %j", async (...options) => {
    const fixture = await fixtureClient();
    expect((await runCli(["client", "project", "add", ...options, "--json"], fixture.environment)).code).toBe(2);
    expect(fixture.requests).toHaveLength(0);
  });

  it("preserves an uncertain registration error without automatic resubmission", async () => {
    const error = { code: "request_timeout", message: "Registration completion is unknown", nextAction: "Inspect the app before retrying." };
    const fixture = await fixtureClient(() => ({ status: 504, body: { ok: false, error } }));
    const result = await runCli(["client", "project", "add", "/plain", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.client_project.error", error });
    expect(fixture.requests).toHaveLength(1);
  });

  it("does not submit to an app without project registration capability", async () => {
    const fixture = await fixtureClient(undefined, ["terminal_pane.create_v1"]);
    const result = await runCli(["client", "project", "add", "/plain", "--json"], fixture.environment);
    expect(JSON.parse(result.stderr).error.code).toBe("client_capability_missing");
    expect(fixture.requests).toHaveLength(0);
  });

  it("keeps --register-backend out of the app transaction and reports a backend-less attempt as failed, exit 1", async () => {
    expect(parseClientPresentationCommand(["project", "add", "/plain", "--register-backend"])).toMatchObject({
      registerBackend: true, body: { hostId: "local", path: "/plain" },
    });
    expect(parseClientPresentationCommand(["project", "add", "/plain"]).registerBackend).toBe(false);
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }));
    const result = await runCli(["client", "project", "add", "/plain", "--register-backend", "--json"], fixture.environment);
    // The app registration succeeded and is reported; the isolated HOME has no
    // local backend profile, so the requested backend registration could not run.
    expect(result.code).toBe(1);
    expect(fixture.requests).toHaveLength(1);
    expect(fixture.requests[0].body).toEqual({ hostId: "local", path: "/plain" });
    const report = JSON.parse(result.stdout);
    expect(report).toMatchObject({ kind: "dure.client_project.add", registration });
    expect(report.backendProject).toMatchObject({ state: "unavailable", registration: "failed", backendProfileId: "local" });
    expect(typeof report.backendProject.reason).toBe("string");
    expect(report.backendProject.registerCommand).toMatch(/^dure projects register project-[a-f0-9]{12} --path '\/plain' --backend local$/);
    const text = await runCli(["client", "project", "add", "/plain", "--register-backend"], fixture.environment);
    expect(text.code).toBe(1);
    expect(text.stdout).toContain("requested but not performed");
    expect(text.stdout).toContain(report.backendProject.registerCommand);
  });

  it("--register-backend registers an SSH folder through the backend profile that reaches its app host", async () => {
    const path = "/srv/operations";
    const projectId = `project-${createHash("sha256").update(path).digest("hex").slice(0, 12)}`;
    const sshRegistration = { ...registration, hostId: "ssh-1", project: { id: "proj-ssh", name: "operations", path, kind: "ssh", sshHostId: "ssh-1" } };
    const appHost = { id: "ssh-1", name: "Build box", host: "remote.example.test", port: 22, user: "dure", auth: "key" };
    const fixture = await fixtureClient(
      ({ url }) => ({ status: 200, body: url === "/ssh/hosts/get" ? { ok: true, host: appHost } : { ok: true, registration: sshRegistration } }),
      ["project_registration.add_v1", "ssh_hosts.get_v1"],
    );
    // The profile `dure backend install remote-build --host ssh-1` pins: the
    // app host's destination, and an `ssh` stub answering as its backend.
    const backend = installRemoteBackendFixture(join(fixture.home, ".dure"), [], {
      capabilities: ["projects.register", "projects.resolve"],
      results: {
        "projects.resolve": { schemaVersion: 1, project: null, root: null },
        "projects.register": { schemaVersion: 1, project: { id: projectId, displayName: "operations",
          rootId: `root_${"0".repeat(32)}`, repositoryId: `repo_${"0".repeat(32)}` } },
      },
    });
    const environment = { ...fixture.environment, PATH: `${backend.bin}:${process.env.PATH}`,
      DURE_SESSION_REQUEST_LOG: backend.requestLog,
      DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build", DURE_BACKEND_KNOWN_HOSTS_FILE: backend.knownHostsFile };
    const result = await runCli(["client", "project", "add", path, "--host", "ssh-1", "--register-backend", "--json"], environment);
    expect(result.code, result.stderr || result.stdout).toBe(0);
    expect(fixture.requests.map(({ url, body }) => [url, body])).toEqual([
      ["/project/add", { hostId: "ssh-1", path }],
      ["/ssh/hosts/get", { hostId: "ssh-1" }],
    ]);
    const backendRequests = readFileSync(backend.requestLog, "utf8").trim().split("\n").map((line) => JSON.parse(line));
    expect(backendRequests.map(({ operation }) => operation)).toEqual(["projects.resolve", "projects.register", "projects.resolve"]);
    expect(backendRequests[1].body).toEqual({ schemaVersion: 1, projectId, displayName: "operations", root: path });
    expect(JSON.parse(result.stdout).backendProject).toEqual({
      state: "registered", backendProfileId: "remote-build", executionHost: "local", projectId, root: path,
      registration: "created", scheduleArguments: ["--project", projectId, "--backend", "remote-build"],
    });
  });

  it("leaves the default path untouched: no flag means no backend write and exit 0", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }));
    const result = await runCli(["client", "project", "add", "/plain", "--json"], fixture.environment);
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout).backendProject).toMatchObject({ registration: "not_requested" });
  });

  it("exposes registerBackend through the shared MCP tool with the same receipt and error signal", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, registration } }));
    const cli = await runCli(["client", "project", "add", "/plain", "--register-backend", "--json"], fixture.environment);
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_project_add", arguments: { path: "/plain", registerBackend: true },
    } }, { DURE_HOME: join(fixture.home, ".dure"), DURE_BACKEND_PROFILE: "runtime-backend" });
    expect(mcp.isError).toBe(true);
    expect(mcp.structuredContent.backendProject).toMatchObject({ registration: "failed" });
    expect(mcp.structuredContent.registration).toEqual(JSON.parse(cli.stdout).registration);
    expect(fixture.requests).toHaveLength(2);
    expect(fixture.requests[0].body).toEqual(fixture.requests[1].body);
    const rejected = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_project_add", arguments: { path: "/plain", registerBackend: "yes" },
    } }, { DURE_HOME: join(fixture.home, ".dure") });
    expect(rejected.isError).toBe(true);
    expect(fixture.requests).toHaveLength(2);
  });
});

describe("Dure connected-client pane CLI", () => {
  it("creates a terminal through the same CLI and MCP transaction without a reference pane", async () => {
    const pane = { panelId: "term:shell-1", sessionId: "shell-1", workspaceId: "native-1",
      spaceId: "space-current", hostId: "local", cwd: "/qa/plain-folder", attachment: { state: "attached" } };
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, pane } }));
    const result = await runCli(["client", "pane", "create", "--cwd", pane.cwd, "--json"], fixture.environment);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.client_pane.create", pane });
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_pane_create", arguments: { cwd: pane.cwd },
    } }, { DURE_HOME: join(fixture.home, ".dure") });
    expect(mcp.isError).toBe(false);
    expect(mcp.structuredContent).toEqual(JSON.parse(result.stdout));
    expect(fixture.requests).toHaveLength(2);
    expect(fixture.requests[0]).toEqual(fixture.requests[1]);
    expect(fixture.requests[0]).toMatchObject({ url: "/hmux/create", body: { cwd: pane.cwd, hostId: "local" } });
  });

  it("does not let an older app silently create locally for an SSH request", async () => {
    const fixture = await fixtureClient(undefined, []);
    const result = await runCli(["client", "pane", "create", "--host", "ssh-1", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("client_capability_missing");
    expect(fixture.requests).toHaveLength(0);
  });

  it.each(["space-1", "Selected", null])("selects the requested or invoking Space, not the first: %s", async (space) => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, pane: { panelId: "term:new" } } }));
    terminalSpaces(fixture);
    const environment = { ...fixture.environment, HMUX_SESSION_ID: "source-1", HMUX_WORKSPACE_ID: "native-source" };
    const result = await runCli(["client", "pane", "create", ...(space ? ["--space", space] : []), "--cwd", "./plain", "--json"], environment);
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(fixture.requests).toHaveLength(1);
    expect(fixture.requests[0].body).toEqual({ hostId: "local", cwd: join(process.cwd(), "plain"), spaceId: "space-1" });
  });

  it("keeps an explicit ID usable without a saved Space projection", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, pane: { panelId: "term:new" } } }));
    const result = await runCli(["client", "pane", "create", "--space-id", "space-remote", "--host", "ssh-1", "--cwd", "/srv/plain", "--json"], fixture.environment);
    expect(result.code).toBe(0);
    expect(fixture.requests[0].body).toEqual({ spaceId: "space-remote", hostId: "ssh-1", cwd: "/srv/plain" });
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_pane_create", arguments: { spaceId: "space-remote", hostId: "ssh-1", cwd: "/srv/plain" },
    } }, { DURE_HOME: join(fixture.home, ".dure"), DURE_BACKEND_PROFILE: "runtime-backend" });
    expect(mcp.isError).toBe(false);
    expect(fixture.requests[1]).toEqual(fixture.requests[0]);
  });

  it.each([
    ["Selected", ["Same", "Same"], "client_space_not_found"],
    ["Same", ["Same", "Same"], "client_space_ambiguous"],
  ])("refuses an unresolved Space before any create: %s", async (space, names, code) => {
    const fixture = await fixtureClient();
    terminalSpaces(fixture, names);
    const result = await runCli(["client", "pane", "create", "--space", space, "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe(code);
    expect(fixture.requests).toHaveLength(0);
  });

  it("preserves the remote default cwd and an actionable refusal without retry", async () => {
    const error = { code: "remote_hmux_host_not_registered", message: "Host missing", nextAction: "Register the SSH host in Dure." };
    const fixture = await fixtureClient(() => ({ status: 409, body: { ok: false, error } }));
    const result = await runCli(["client", "pane", "create", "--host", "ssh-missing", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error).toEqual(error);
    expect(fixture.requests).toHaveLength(1);
    expect(fixture.requests[0].body).toEqual({ hostId: "ssh-missing" });
  });

  it("carries a local create's rollback outcome to CLI and MCP callers", async () => {
    const error = {
      code: "hmux_pane_attachment_timeout",
      message: "native attachment for window:main:desktop:space-1:pane:term:s did not acknowledge w/s",
      retryable: true,
      nextAction: "Nothing was kept: this request's pane and Hmux session were removed. Creating the terminal again is safe.",
    };
    const fixture = await fixtureClient(() => ({ status: 409, body: { ok: false, error } }));
    const result = await runCli(["client", "pane", "create", "--cwd", "/qa/plain-folder", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error).toEqual(error);
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_pane_create", arguments: { cwd: "/qa/plain-folder" },
    } }, { DURE_HOME: join(fixture.home, ".dure") });
    expect(mcp.isError).toBe(true);
    expect(mcp.structuredContent.error).toEqual(error);
    const human = await runCli(["client", "pane", "create", "--cwd", "/qa/plain-folder"], fixture.environment);
    expect(human.stderr).toContain(`→ ${error.nextAction}`);
    expect(fixture.requests).toHaveLength(3);
  });

  it("rejects unsupported backend options and conflicting Space options", async () => {
    const fixture = await fixtureClient();
    for (const options of [["--backend", "remote"], ["--space", "A", "--space-id", "B"]]) {
      const result = await runCli(["client", "pane", "create", ...options, "--json"], fixture.environment);
      expect(result.code).toBe(2);
    }
    expect(fixture.requests).toHaveLength(0);
  });

  it("keeps app presentation independent of the invoking agent's backend profile", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, pane: { panelId: "term:new", hostId: "ssh-1" } } }));
    const environment = { ...fixture.environment, DURE_BACKEND_PROFILE: "runtime-backend" };
    const result = await runCli(["client", "pane", "create", "--host", "ssh-1", "--json"], environment);
    expect(result.code).toBe(0);
    expect(fixture.requests[0].body).toEqual({ hostId: "ssh-1" });
  });

  it("preserves arguments and refused outcomes through both CLI and MCP", async () => {
    const result = { outcome: "refused", error: { code: "source_retained", message: "The source is busy.", retryable: true } };
    const fixture = await fixtureClient(() => ({ status: 200, body: {
      ok: true, pane: { paneId: "agent:agent-1", invoked: "settings.effort", result },
    } }));
    const args = { value: "high", expectedSourceRevision: 12, expectedConversationId: "conversation-original" };
    const cli = await runCli(["client", "pane", "act", "agent:agent-1", "settings.effort", "--args-json", JSON.stringify(args), "--idempotency-key", "edit-1", "--json"], fixture.environment);
    expect(cli.code).toBe(2);
    expect(JSON.parse(cli.stdout).pane.result).toEqual(result);
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_pane_act", arguments: { paneId: "agent:agent-1", actionId: "settings.effort", arguments: args, idempotencyKey: "edit-1" },
    } }, { DURE_HOME: join(fixture.home, ".dure") });
    expect(mcp.isError).toBe(true);
    expect(mcp.structuredContent).toEqual(JSON.parse(cli.stdout));
    expect(fixture.requests).toHaveLength(2);
    expect(fixture.requests[0]).toEqual(fixture.requests[1]);
    expect(fixture.requests[0].body).toEqual({ targetPanelId: "agent:agent-1", actionId: "settings.effort", arguments: args, idempotencyKey: "edit-1" });
  });

  it("rejects malformed arguments and missing MCP retry identity before dispatch", async () => {
    const fixture = await fixtureClient();
    const cli = await runCli(["client", "pane", "act", "agent:agent-1", "settings.effort", "--args-json", "[]", "--json"], fixture.environment);
    expect(cli.code).toBe(2);
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/call", params: {
      name: "app_pane_act", arguments: { paneId: "agent:agent-1", actionId: "settings.effort" },
    } }, { DURE_HOME: join(fixture.home, ".dure") });
    expect(mcp.structuredContent.error.code).toBe("invalid_request");
    expect(fixture.requests).toHaveLength(0);
  });

  it("discovers exact pane IDs across windows without exposing the raw agent registry", async () => {
    const fixture = await fixtureClient();
    writeFileSync(join(fixture.home, ".dure", "agents.json"), JSON.stringify({
      updatedAt: 123, agents: [{ credential: "private-fixture-value" }],
      clientPresentation: {
        schemaVersion: 3, complete: true,
        spaces: ["main", "popout-1"].map((windowLabel) => ({
          id: `space-${windowLabel}`, name: windowLabel, kind: windowLabel === "main" ? "desktop" : "popout", windowLabel,
          panes: [{ id: `agent:${windowLabel}`, type: "agent", component: "agent", agentId: windowLabel, title: "Task", binding: null }],
        })),
        limits: { maxSpaces: 64, maxPanesPerSpace: 128, maxTotalPanes: 512 },
        truncation: { spaces: false, panes: false, omittedSpaceCount: 0, omittedPaneCount: 0 },
      },
    }));
    const cli = await runCli(["client", "observe", "--json"], fixture.environment);
    expect(cli).toMatchObject({ code: 0, stderr: "" });
    const report = JSON.parse(cli.stdout);
    expect(report.presentation.spaces.flatMap((space) => space.panes.map((pane) => pane.id))).toEqual(["agent:main", "agent:popout-1"]);
    expect(report.presentation.source).toBe("saved_client_projection");
    expect(report.presentation.ageMs).toBeGreaterThan(0);
    // Pane state answers only mounted panes; liveness for every listed pane lives in spaces show (#629).
    expect(report.nextAction).toContain("dure spaces show <space-id>");
    expect(cli.stdout).not.toContain("private-fixture-value");
    expect(fixture.requests[0]).toMatchObject({ method: "GET", url: "/ping" });
  });
  it("opens one exact pane workspace through the connected client", async () => {
    const fixture = await fixtureClient(() => ({
      status: 200,
      body: {
        ok: true,
        workspace: {
          spaceId: "space-a",
          panelId: "agent:agent-1",
          kind: "agent",
          canonicalPath: "/repo/.worktrees/agent-1",
          targetId: "cursor",
        },
      },
    }));

    const result = await runCli(
      [
        "client",
        "workspace",
        "open",
        "agent:agent-1",
        "--space-id",
        "space-a",
        "--target",
        "cursor",
        "--json",
      ],
      fixture.environment,
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({
      apiVersion: "dure.client-presentation/v1",
      kind: "dure.client_workspace.open",
      workspace: {
        spaceId: "space-a",
        panelId: "agent:agent-1",
        canonicalPath: "/repo/.worktrees/agent-1",
        targetId: "cursor",
      },
    });
    expect(fixture.requests).toEqual([
      {
        method: "POST",
        url: "/workspace/open-external",
        authorization: "Bearer client-control-token",
        body: {
          panelId: "agent:agent-1",
          spaceId: "space-a",
          desktopId: "space-a",
          targetId: "cursor",
        },
      },
    ]);
  });

  it("keeps help as an exact identity outside a help position", () => {
    expect(
      parseClientPresentationCommand([
        "pane",
        "split",
        "help",
        "--cwd",
        "help",
      ]),
    ).toMatchObject({
      help: false,
      action: "split",
      body: {
        referenceSessionId: "help",
        cwd: "help",
      },
    });
  });

  it("times out a stalled app-control request", async () => {
    const fetchImpl = (_url, { signal }) =>
      new Promise((_, reject) => {
        signal.addEventListener("abort", () => reject(signal.reason), {
          once: true,
        });
      });

    await expect(
      requestAppControl({
        descriptor: { port: 1, token: "fixture-token" },
        path: "/pane/create",
        fetchImpl,
        timeoutMs: 5,
      }),
    ).rejects.toMatchObject({ code: "client_request_timeout" });
  });

  it.each(["ECONNREFUSED", "ECONNRESET"])(
    "preserves the transport cause and makes only one request for %s",
    async (code) => {
      const cause = new TypeError("fetch failed", {
        cause: Object.assign(new Error("private cause detail"), { code }),
      });
      let attempts = 0;
      const error = await requestAppControl({
        descriptor: { port: 43210, token: "fixture-token" },
        path: "/pane/create",
        fetchImpl: async () => {
          attempts += 1;
          throw cause;
        },
      }).catch((failure) => failure);

      expect(error).toMatchObject({ code: "client_request_failed", cause });
      expect(attempts).toBe(1);
      expect(error.message).not.toContain("private cause detail");
      expect(error.message).not.toContain("fixture-token");
      expect(error.message).toContain("dure diagnostics --json");
      expect(error.message).toContain("inspect the original delivery before resending");
      if (code === "ECONNREFUSED") {
        expect(error.message).toContain("ECONNREFUSED");
        expect(error.message).toContain("127.0.0.1:43210");
      } else {
        expect(error.message).toContain(cause.message);
      }
    },
  );

  it("gives the caller's advice for the codes it names and the general advice otherwise", async () => {
    const advice = { client_unavailable: "Open the app that keeps it.", ssh_host_not_found: "Add it first." };
    const refusing = (code) => async () => new Response(JSON.stringify({ ok: false, error: { code, message: "Refused" } }));
    const request = (descriptor, options = {}) => requestAppControl({ descriptor, path: "/ssh/hosts/get", ...options })
      .catch((failure) => failure);

    const missing = await request(null, { advice });
    expect(missing).toMatchObject({ code: "client_unavailable",
      message: "No connected Dure client was found. The Dure app must be running. Open the app that keeps it." });
    const descriptor = { port: 43210, token: "fixture-token" };
    expect((await request(descriptor, { advice, fetchImpl: refusing("ssh_host_not_found") })).message)
      .toBe("Refused. Add it first.");
    // A code the app sends is not looked up on the object's prototype.
    expect((await request(descriptor, { advice, fetchImpl: refusing("constructor") })).message).toBe("Refused");
    expect((await request(null)).message).toContain("inspect the original delivery before resending");
  });

  it("points to dure diagnostics when the descriptor says the listener gave up", async () => {
    const localApi = { state: "failed", restarts: 3, consecutiveFailures: 12, skippedProbes: 0,
      lastFailure: null };
    const request = (descriptor) => requestAppControl({
      descriptor, path: "/pane/create",
      fetchImpl: async () => { throw new TypeError("fetch failed"); },
    }).catch((failure) => failure);

    const failed = await request({ port: 43210, token: "fixture-token", localApi });
    expect(failed).toMatchObject({ code: "client_request_failed" });
    expect(failed.message).toContain("its local API listener stopped and it gave up restarting it; dure diagnostics shows why");
    const unmarked = await request({ port: 43210, token: "fixture-token" });
    expect(unmarked.message).not.toContain("local API listener");
  });

  // An agent on a server has no app beside it (#2713).
  it.each([
    ["in front", ["--window"]],
    ["in a pane", ["--space-id", "space-a"]],
  ])("tells an agent without an app here to link the file it wanted to show %s", async (_where, placement) => {
    const result = await runCli(["client", "pane", "open", "file", "/srv/report.csv", ...placement, "--json"],
      isolatedHome().environment);
    expect(result.code).toBe(2);
    const { error } = JSON.parse(result.stderr);
    expect(error.code).toBe("client_unavailable");
    expect(error.message).toContain("link the file in your answer instead");
    expect(error.message).not.toContain("inspect the original delivery");
  });

  it("documents the connected-client boundary without loading app state", async () => {
    const fixture = isolatedHome();

    const result = await runCli(
      ["client", "pane", "--help"],
      fixture.environment,
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toContain("dure client pane split");
    expect(result.stdout).toContain("dure client pane close");
    expect(result.stdout).toContain("client_unavailable");
    // The pane help is the pane commands'; dure client --help lists every client command.
    const client = await runCli(["client", "--help"], fixture.environment);
    expect(client).toMatchObject({ code: 0, stderr: "" });
    expect(client.stdout).toContain("dure client workspace open");
    expect(client.stdout).toContain("dure client pane split");
  });

  it("splits through the existing correlated pane route", async () => {
    const fixture = await fixtureClient(() => ({
      status: 200,
      body: {
        ok: true,
        pane: {
          spaceId: "space-a",
          desktopId: "space-a",
          panelId: "term:new",
          referencePanelId: "agent:source",
          direction: "right",
        },
      },
    }));

    const result = await runCli(
      [
        "client",
        "pane",
        "split",
        "session-source",
        "--reference-panel-id",
        "agent:source",
        "--direction",
        "right",
        "--cwd",
        "/repo",
        "--json",
      ],
      fixture.environment,
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({
      schemaVersion: 1,
      apiVersion: "dure.client-pane/v1",
      kind: "dure.client_pane.split",
      client: {
        channel: "stable",
        generation: "client-generation-1",
      },
      pane: { panelId: "term:new", direction: "right" },
    });
    expect(fixture.requests).toEqual([
      {
        method: "POST",
        url: "/pane/create",
        authorization: "Bearer client-control-token",
        body: {
          referenceSessionId: "session-source",
          referencePanelId: "agent:source",
          direction: "right",
          cwd: "/repo",
        },
      },
    ]);
  });

  it("reads one pane's registered state through the client", async () => {
    const fixture = await fixtureClient(() => ({
      status: 200,
      body: {
        ok: true,
        pane: {
          paneId: "agent:agent-1",
          status: "attach_failed",
          error: "connect to Hmux Host failed",
          context: "agent=agent-1 pane=agent:agent-1",
          actions: ["resume"],
        },
      },
    }));

    const result = await runCli(
      ["client", "pane", "state", "agent:agent-1", "--json"],
      fixture.environment,
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.client_pane.state",
      pane: { paneId: "agent:agent-1", status: "attach_failed" },
    });
    expect(fixture.requests).toEqual([
      {
        method: "POST",
        url: "/pane/state",
        authorization: "Bearer client-control-token",
        body: { targetPanelId: "agent:agent-1" },
      },
    ]);
  });

  it("invokes one named pane action through the exact UI handler route", async () => {
    const fixture = await fixtureClient(() => ({
      status: 200,
      body: {
        ok: true,
        pane: { paneId: "agent:agent-1", invoked: "resume", status: "attached" },
      },
    }));

    const result = await runCli(
      ["client", "pane", "act", "agent:agent-1", "resume", "--json"],
      fixture.environment,
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.client_pane.act",
      pane: { paneId: "agent:agent-1", invoked: "resume" },
    });
    expect(fixture.requests).toEqual([
      {
        method: "POST",
        url: "/pane/act",
        authorization: "Bearer client-control-token",
        body: { targetPanelId: "agent:agent-1", actionId: "resume" },
      },
    ]);
  });

  it("relays typed pane-action refusals with machine guidance", async () => {
    const fixture = await fixtureClient(() => ({
      status: 409,
      body: {
        ok: false,
        error: {
          code: "pane_action_unavailable",
          message: "pane agent:agent-1 does not offer action explode",
          retryable: false,
          nextAction: "available actions: resume",
        },
      },
    }));

    const result = await runCli(
      ["client", "pane", "act", "agent:agent-1", "explode", "--json"],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      kind: "dure.client_pane.error",
      error: {
        code: "pane_action_unavailable",
        retryable: false,
        nextAction: "available actions: resume",
      },
    });
  });

  it("refuses a destructive close before client I/O without confirmation", async () => {
    const fixture = await fixtureClient();

    const result = await runCli(
      ["client", "pane", "close", "term:a", "--json"],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(result.stdout).toBe("");
    expect(JSON.parse(result.stderr)).toMatchObject({
      kind: "dure.client_pane.error",
      action: "close",
      error: { code: "confirmation_required" },
    });
    expect(fixture.requests).toEqual([]);
  });

  it("closes one exact pane and preserves canonical Space identity", async () => {
    const fixture = await fixtureClient(() => ({
      status: 200,
      body: {
        ok: true,
        closed: {
          panelId: "term:a",
          spaceId: "space-a",
          desktopId: "space-a",
          mode: "live",
        },
      },
    }));

    const result = await runCli(
      [
        "client",
        "pane",
        "close",
        "term:a",
        "--space-id",
        "space-a",
        "--yes",
        "--json",
      ],
      fixture.environment,
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.client_pane.close",
      pane: { panelId: "term:a", spaceId: "space-a", mode: "live" },
    });
    expect(fixture.requests).toEqual([
      {
        method: "POST",
        url: "/pane/close",
        authorization: "Bearer client-control-token",
        body: {
          targetPanelId: "term:a",
          spaceId: "space-a",
          desktopId: "space-a",
          confirm: true,
        },
      },
    ]);
  });

  it("requires an exact Space before a confirmed close reaches the client", async () => {
    const fixture = await fixtureClient();

    const result = await runCli(
      ["client", "pane", "close", "term:a", "--yes", "--json"],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      action: "close",
      error: { code: "invalid_request" },
    });
    expect(result.stderr).toContain("--space-id");
    expect(fixture.requests).toEqual([]);
  });

  it("reports a missing connected client as a typed error", async () => {
    const fixture = isolatedHome();

    const result = await runCli(
      ["client", "pane", "split", "session-source", "--json"],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(result.stdout).toBe("");
    expect(JSON.parse(result.stderr)).toMatchObject({
      kind: "dure.client_pane.error",
      action: "split",
      error: { code: "client_unavailable" },
    });
  });

  it("rejects a missing option value before loading client state", async () => {
    const fixture = isolatedHome();

    const result = await runCli(
      [
        "client",
        "pane",
        "split",
        "session-source",
        "--direction",
        "--json",
      ],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      action: "split",
      error: { code: "invalid_request" },
    });
    expect(result.stderr).toContain("--direction");
  });

  it("preserves a typed refusal from the existing pane transaction", async () => {
    const fixture = await fixtureClient(() => ({
      status: 404,
      body: {
        ok: false,
        error: { code: "pane_not_found", message: "exact pane is absent" },
      },
    }));

    const result = await runCli(
      [
        "client",
        "pane",
        "close",
        "term:absent",
        "--space-id",
        "space-a",
        "--yes",
        "--json",
      ],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      action: "close",
      error: { code: "pane_not_found", message: "exact pane is absent" },
    });
    expect(result.stderr).not.toContain("client-control-token");
    expect(fixture.requests).toHaveLength(1);
  });

  it("bounds a client response while reading its body", async () => {
    const fixture = await fixtureClient(() => ({
      status: 200,
      body: {
        ok: true,
        pane: { padding: "x".repeat(1024 * 1024) },
      },
    }));

    const result = await runCli(
      ["client", "pane", "split", "session-source", "--json"],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      action: "split",
      error: { code: "client_response_too_large" },
    });
    expect(result.stderr).not.toContain("client-control-token");
  });

  it("rejects conflicting Space aliases before client I/O", async () => {
    const fixture = await fixtureClient();

    const result = await runCli(
      [
        "client",
        "pane",
        "close",
        "term:a",
        "--space-id",
        "space-a",
        "--desktop-id",
        "space-b",
        "--yes",
        "--json",
      ],
      fixture.environment,
    );

    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      error: { code: "client_space_identity_conflict" },
    });
    expect(fixture.requests).toEqual([]);
  });
});

describe("mobile pane opening through the shared client transport", () => {
 it("opens the exact Space over CLI and MCP without creating a terminal", async () => {
  const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, pane: { panelId: "mobile", spaceId: "space-1", component: "mobileSimulator", reused: true } } }), ["mobile_pane.open_v1"]);
  terminalSpaces(fixture);
  const cli = await runCli(["client", "pane", "open", "mobile", "--space", "Selected", "--json"], fixture.environment);
  expect(cli).toMatchObject({ code: 0, stderr: "" });
  expect(JSON.parse(cli.stdout)).toMatchObject({ action: "open", pane: { panelId: "mobile", reused: true } });
  const mcp = await handleMcpRequest({ jsonrpc: "2.0", id: 42, method: "tools/call", params: { name: "app_pane_open", arguments: { tool: "mobile", spaceId: "space-1" } } }, { DURE_HOME: join(fixture.home, ".dure") });
  expect(mcp.isError).not.toBe(true);
  expect(fixture.requests.filter((request) => request.method === "POST")).toHaveLength(2);
  for (const request of fixture.requests.filter((request) => request.method === "POST")) expect(request).toMatchObject({ url: "/pane/open", body: { tool: "mobile", spaceId: "space-1" } });
 });
 it("refuses unsupported tools, missing Space and unsupported app capabilities before mutation", async () => {
  expect(() => parseClientPresentationCommand(["pane", "open", "mobile"])).toThrow();
  expect(() => parseClientPresentationCommand(["pane", "open", "unknown", "--space-id", "exact"])).toThrow();
  const fixture = await fixtureClient(undefined, []);
  const result = await runCli(["client", "pane", "open", "mobile", "--space-id", "exact", "--json"], fixture.environment);
  expect(result.code).toBe(2); expect(JSON.parse(result.stderr).error.code).toBe("client_capability_missing");
  expect(fixture.requests.filter((request) => request.method === "POST")).toEqual([]);
 });
 it("says what to use instead when pane open or close gets words it doesn't take", () => {
  for (const [args, message] of [
   [["pane", "open", "file"], "pane open file needs a PATH."],
   [["pane", "open", "file", "https://example.com/report.html"],
    "pane open file takes a file on this computer, not a URL. For a website: dure browser open-url URL."],
   [["pane", "open", "browser"], "pane open takes mobile or file PATH. For a website: dure browser open-url URL."],
   [["pane", "open", "file", ""], "pane open file needs a PATH."],
   [["pane", "open", "file", "/srv/report.csv", "--backend", "devbox"],
    "pane open takes no --backend: it shows what is on this computer. An agent that runs on the other computer links the file in its answer, as [/path/report.csv](/path/report.csv)."],
   [["pane", "open", "file", "/srv/report.csv", "--host=ssh-1"], "pane open takes no --host: it shows what is on this computer. An agent"],
   [["pane", "move", "term:1", "--space", "Review"],
    "pane move takes the Spaces' IDs, not their names: --from-space-id ID --space-id ID. dure client observe shows them."],
   [["pane", "close", "term:1", "--space", "Review", "--yes"],
    "pane close takes the Space's ID, not its name: --space-id ID. dure client observe shows it."],
  ]) expect(() => parseClientPresentationCommand(args), args.join(" ")).toThrow(message);
  // A phone simulator is no file: the refusal stops at what the command shows.
  expect(() => parseClientPresentationCommand(["pane", "open", "mobile", "--host", "ssh-1", "--space-id", "exact"]))
   .toThrow(/^pane open takes no --host: it shows what is on this computer\.$/);
  // A file URL is no website: it keeps the path rule's own words.
  expect(() => parseClientPresentationCommand(["pane", "open", "file", "file:///srv/report.csv"])).toThrow("must be a local filesystem path");
 });
});

describe("local file pane opening", () => {
  const receipt = (body, patch = {}) => ({ ok: true, pane: {
    panelId: "file-pane", spaceId: body.spaceId, component: "fileviewer",
    mounted: true, reused: false, file: { source: "local", path: body.path }, ...patch,
  } });

  it("resolves a spaced relative path and a named Space through the CLI", async () => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: receipt(body) }), ["file_pane.open_v1"]);
    terminalSpaces(fixture);
    const result = await runCli(["client", "pane", "open", "file", "reports/a b.md", "--space", "Selected", "--json"], { ...fixture.environment, DURE_BACKEND_PROFILE: "remote-ignored" });
    expect(result.code, result.stderr).toBe(0);
    expect(fixture.requests).toHaveLength(1);
    expect(fixture.requests[0]).toMatchObject({ url: "/pane/open", body: { tool: "file", path: resolve("reports/a b.md"), spaceId: "space-1" } });
    expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.client_pane.open", pane: { panelId: "file-pane", spaceId: "space-1", file: { path: resolve("reports/a b.md"), source: "local" }, mounted: true } });
  });

  it("opens the file in the invoking pane's Space when no Space is named", async () => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: receipt(body) }), ["file_pane.open_v1"]);
    terminalSpaces(fixture);
    const environment = { ...fixture.environment, HMUX_SESSION_ID: "source-1", HMUX_WORKSPACE_ID: "native-source" };
    const result = await runCli(["client", "pane", "open", "file", "report.html", "--json"], environment);
    expect(result.code, result.stderr).toBe(0);
    expect(fixture.requests).toHaveLength(1);
    expect(fixture.requests[0]).toMatchObject({ url: "/pane/open", body: { tool: "file", path: resolve("report.html"), spaceId: "space-1" } });
  });

  it("asks for a Space when the invoking pane is not open in the client", async () => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: receipt(body) }), ["file_pane.open_v1"]);
    terminalSpaces(fixture);
    const environment = { ...fixture.environment, HMUX_SESSION_ID: "elsewhere", HMUX_WORKSPACE_ID: "native-source" };
    const result = await runCli(["client", "pane", "open", "file", "report.html", "--json"], environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error).toMatchObject({ code: "invalid_request", message: expect.stringContaining("--space") });
    expect(fixture.requests).toEqual([]);
  });

  it("opens an HTML path in an exact Space without a projection and reports opened in human output", async () => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: receipt(body, { reused: true }) }), ["file_pane.open_v1"]);
    const result = await runCli(["client", "pane", "open", "file", resolve("page.html"), "--space-id", "exact"], fixture.environment);
    expect(result.code, result.stderr).toBe(0);
    expect(result.stdout).toContain("client pane opened");
    expect(result.stdout).toContain("exact/file-pane");
    expect(fixture.requests).toHaveLength(1);
  });

  it.each([
    ["file"], ["file", "report.md"],
    ["file", "file:///tmp/report.html", "--space-id", "exact"],
    ["file", "https://example.com/a.md", "--space-id", "exact"],
    ["file", "report.md", "--space-id", "exact", "--host", "ssh"],
    ["file", "report.md", "--space-id", "exact", "--backend", "remote"],
    ["file", "report.md", "--space-id", "exact", "--space", "Name"],
    ["file", "report.md", "extra.html", "--space-id", "exact"],
    ["mobile", "report.md", "--space-id", "exact"],
  ])("refuses invalid local file grammar before any app request: %j", async (...tail) => {
    const fixture = await fixtureClient(undefined, ["file_pane.open_v1"]);
    const result = await runCli(["client", "pane", "open", ...tail, "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("invalid_request");
    expect(fixture.requests).toEqual([]);
  });

  it("requires the file capability before mutation, even when mobile opening is supported", async () => {
    const fixture = await fixtureClient(undefined, ["mobile_pane.open_v1"]);
    const result = await runCli(["client", "pane", "open", "file", "report.md", "--space-id", "exact", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("client_capability_missing");
    expect(fixture.requests).toEqual([]);
  });

  it.each([
    { spaceId: "wrong-space" }, { component: "browser" }, { mounted: false },
    { file: { path: "/remote/report.md", source: "ssh", hostId: "remote" } },
  ])("rejects an unconfirmed file receipt without retrying: %j", async (patch) => {
    const fixture = await fixtureClient(({ body }) => ({ status: 200, body: receipt(body, patch) }), ["file_pane.open_v1"]);
    const result = await runCli(["client", "pane", "open", "file", "report.md", "--space-id", "exact", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("client_response_invalid");
    expect(fixture.requests).toHaveLength(1);
  });

  it("discovers file opening in offline help and the shipped guide", async () => {
    const { environment } = isolatedHome();
    for (const args of [["--help"], ["client", "pane", "open", "--help"], ["skills", "get", "dure"]]) {
      const result = await runCli(args, environment);
      expect(result.code, result.stderr).toBe(0);
      expect(result.stdout).toContain("dure client pane open file");
    }
  });
});

describe("file presentation window", () => {
  const capabilities = ["file_pane.open_v1", "file_window.present_v1"];
  function dispatcherClient(patch = {}) {
    let presented = 0;
    return fixtureClient(async ({ body }) => {
      let receipt;
      await dispatchCliDesktopPaneRequest({ reqId: `present-${presented}`, action: "pane.open", params: body }, {
        routeToSpaceOwner: async () => { throw new Error("window placement must not route to a Space"); },
        claim: async () => true,
        complete: async (_id, result) => { receipt = result; },
        ownsFilePresentation: () => true,
        presentFile: async (path, presenterSessionId) => ({
          label: "win-presentation", file: { source: "local", path }, reused: presented++ > 0,
          ...(presenterSessionId === "source-1" ? { presenter: { agentId: "agent-1", name: "Reviewer" } } : {}),
          ...patch,
        }),
      });
      return { status: 200, body: receipt };
    }, capabilities);
  }

  it("presents from the CLI and MCP through the app dispatcher, naming the invoking session and never a Space", async () => {
    const fixture = await dispatcherClient();
    terminalSpaces(fixture);
    const environment = { ...fixture.environment, HMUX_SESSION_ID: "source-1", HMUX_WORKSPACE_ID: "native-source", DURE_BACKEND_PROFILE: "remote-ignored" };
    const first = await runCli(["client", "pane", "open", "file", "shots/a b.png", "--window", "--json"], environment);
    expect(first.code, first.stderr).toBe(0);
    expect(fixture.requests).toHaveLength(1);
    expect(fixture.requests[0]).toMatchObject({ url: "/pane/open", authorization: "Bearer client-control-token" });
    expect(fixture.requests[0].body).toEqual({ tool: "file", path: resolve("shots/a b.png"), placement: "window", presenterSessionId: "source-1" });
    expect(JSON.parse(first.stdout)).toEqual({
      schemaVersion: 1, apiVersion: "dure.client-pane/v1", kind: "dure.client_pane.open", action: "open",
      client: expect.any(Object),
      window: { label: "win-presentation", file: { source: "local", path: resolve("shots/a b.png") }, reused: false,
        presenter: { agentId: "agent-1", name: "Reviewer" } },
    });
    const again = await runCli(["client", "pane", "open", "file", resolve("report.pdf"), "--window"], environment);
    expect(again.code, again.stderr).toBe(0);
    expect(again.stdout).toContain(`✓ file presented in the open window → win-presentation: ${resolve("report.pdf")} (by Reviewer)`);
    const mcp = await handleMcpRequest({ jsonrpc: "2.0", id: 7, method: "tools/call", params: {
      name: "app_file_present", arguments: { path: resolve("demo.mp4") } } }, { DURE_HOME: join(fixture.home, ".dure") });
    expect(mcp.isError).toBe(false);
    expect(mcp.structuredContent).toMatchObject({ kind: "dure.client_pane.open", window: { label: "win-presentation", reused: true, file: { path: resolve("demo.mp4") } } });
    expect(fixture.requests.map(({ body }) => body)).toEqual([
      { tool: "file", path: resolve("shots/a b.png"), placement: "window", presenterSessionId: "source-1" },
      { tool: "file", path: resolve("report.pdf"), placement: "window", presenterSessionId: "source-1" },
      { tool: "file", path: resolve("demo.mp4"), placement: "window" },
    ]);
  });

  it("presents outside a Dure pane without a presenter", async () => {
    const fixture = await dispatcherClient();
    const result = await runCli(["client", "pane", "open", "file", resolve("notes.md"), "--window"], fixture.environment);
    expect(result.code, result.stderr).toBe(0);
    expect(result.stdout.trim()).toBe(`✓ file presented → win-presentation: ${resolve("notes.md")}`);
    expect(fixture.requests[0].body).toEqual({ tool: "file", path: resolve("notes.md"), placement: "window" });
  });

  it.each([
    ["file", "a.png", "--window", "--space-id", "exact"],
    ["file", "a.png", "--window", "--space", "Selected"],
    ["file", "--window"],
    ["file", "https://example.com/a.png", "--window"],
    ["file", "a.png", "--window", "--window"],
    ["file", "a.png", "--window", "--host", "ssh"],
    ["mobile", "--window", "--space-id", "exact"],
  ])("refuses invalid window grammar before any app request: %j", async (...tail) => {
    const fixture = await fixtureClient(undefined, capabilities);
    const result = await runCli(["client", "pane", "open", ...tail, "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("invalid_request");
    expect(fixture.requests).toEqual([]);
  });

  it("requires the window capability before mutation, even when file panes are supported", async () => {
    const fixture = await fixtureClient(undefined, ["file_pane.open_v1"]);
    const result = await runCli(["client", "pane", "open", "file", "a.png", "--window", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error).toMatchObject({ code: "client_capability_missing", message: expect.stringContaining("file_window.present_v1") });
    expect(fixture.requests).toEqual([]);
  });

  it.each([
    { label: "" }, { label: undefined }, { reused: "yes" },
    { file: { source: "local", path: "/elsewhere.png" } },
    { file: { source: "ssh", path: resolve("a.png"), hostId: "remote" } },
    { presenter: { agentId: "agent-1", name: 7 } },
  ])("rejects an unconfirmed window receipt without retrying: %j", async (patch) => {
    const fixture = await dispatcherClient(patch);
    const result = await runCli(["client", "pane", "open", "file", "a.png", "--window", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("client_response_invalid");
    expect(fixture.requests).toHaveLength(1);
  });

  it("reports the app's presentation failure", async () => {
    const fixture = await fixtureClient(() => ({ status: 200, body: { ok: false, error: { code: "file_presentation_failed", message: "window creation failed" } } }), capabilities);
    const result = await runCli(["client", "pane", "open", "file", "a.png", "--window", "--json"], fixture.environment);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error).toMatchObject({ code: "file_presentation_failed", message: "window creation failed" });
  });

  it("discovers window presentation in offline help and the shipped guides", async () => {
    const { environment } = isolatedHome();
    for (const args of [["--help"], ["client", "pane", "open", "--help"], ["skills", "get", "dure"], ["skills", "get", "dure-cli"]]) {
      const result = await runCli(args, environment);
      expect(result.code, result.stderr).toBe(0);
      expect(result.stdout).toMatch(/pane open file \S+ --window/);
    }
  });
});

it("refuses background creation on older apps before mutation and keeps explicit selection compatible", async () => {
  const fixture = await fixtureClient(() => ({ status: 200, body: { ok: true, space: { spaceId: "new", name: "Workspace", mounted: true } } }), []);
  const background = await runCli(["client", "space", "create", "--json"], fixture.environment);
  expect(background.code).toBe(2);
  expect(JSON.parse(background.stderr).error.code).toBe("client_capability_missing");
  expect(fixture.requests).toHaveLength(0);
  const selected = await runCli(["client", "space", "create", "--select", "--json"], fixture.environment);
  expect(selected.code, selected.stderr).toBe(0);
  expect(fixture.requests[0].body).toEqual({ select: true });
});

it("moves an exact existing pane through the connected client and retains source/destination in the receipt", async () => {
  const fixture = await fixtureClient(({ body }) => ({ status: 200, body: { ok: true, pane: {
    panelId: body.targetPanelId, fromSpaceId: body.fromSpaceId, spaceId: body.spaceId, moved: true,
  } } }), ["pane.move_v1"]);
  const result = await runCli(["client", "pane", "move", "pane-running", "--from-space-id", "source", "--space-id", "target", "--json"], fixture.environment);
  expect(result.code, result.stderr).toBe(0);
  expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.client_pane.move", pane: { panelId: "pane-running", fromSpaceId: "source", spaceId: "target", moved: true } });
  expect(fixture.requests.map(({ url, body }) => ({ url, body }))).toEqual([{ url: "/pane/move", body: { targetPanelId: "pane-running", fromSpaceId: "source", spaceId: "target" } }]);
});

it("refuses pane movement on an older app without sending a mutation", async () => {
  const fixture = await fixtureClient(undefined, []);
  const result = await runCli(["client", "pane", "move", "pane", "--from-space-id", "source", "--space-id", "target", "--json"], fixture.environment);
  expect(result.code).toBe(2);
  expect(JSON.parse(result.stderr).error.code).toBe("client_capability_missing");
  expect(fixture.requests).toHaveLength(0);
});
