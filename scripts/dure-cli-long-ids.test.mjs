import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";
import { runtimeOf } from "./fixtures/send-backend.mjs";
import { writeRegistry } from "./lib/dure-session-test-fixture.mjs";

// Every ID Dure prints as text is short (#2924). The real CLI, answered by a
// backend whose IDs are as long as the store's, prints no run of 20 or more
// hex characters, or of 32 or more letters and digits, outside --json, where
// the same IDs stay whole. Each command that prints IDs is run here.
const LONG_RUN = /[0-9a-f]{20,}|[0-9A-Za-z]{32,}/u;

// What text prints whole on purpose, each with why (lead-agents, #2924).
const WHOLE_ON_PURPOSE = [
  // An operation ID, as the runs list's next-page cursor also is: --operation-id
  // and --cursor take the whole value.
  /\bspawn-[0-9a-f]{32}\b/gu,
  // dure storage's hint names a stopped holder whole where it can't tell that
  // dure remove resolves its 8 characters alike: a hint must work when run.
  /dure remove agent-[0-9a-f]{32} --backend /gu,
  // Workflow run, task and dispatch IDs stay whole too, since the backend lists
  // none of them to find one by its beginning; no command scanned here prints
  // one, so none is left out yet.
  //
  // These stay whole as well; no command scanned here prints them:
  // - dure runtime's transitions and their fences: switch, hibernate and wake
  //   take whole Agent IDs, and --operation-id and --expected-operation-id
  //   whole operations (the runtime test below leaves out get's first line).
  // - dure hmux rehost: finish and publish take --from-session and --workspace
  //   whole, and its receipts and next steps name what they take.
  // - The hmux attach, upgrade and convert receipts: their Session goes on to
  //   hmux convert --name and --existing-session, which take it whole.
  // - Provider conversation IDs (--conversation, --conversation-id): the
  //   provider's own, sent as they are.
  // - Space and pane IDs, which are no hex IDs and are taken exactly, and the
  //   client placement lines that name them with the Agent ID client unopened
  //   takes whole.
  // - The transcript's header: a copy-ready record, whose Agent ID the
  //   transitions take and whose conversation ID --conversation-id takes.
  // - dure projects register project-…, which makes the ID.
  // - Every message --json also carries: the runtime, rehost and send
  //   refusals, their candidate lists, a Run's first-run guidance, send-keys'
  //   refusals and wait's next action.
];

const hex = (seed, length) => seed.repeat(Math.ceil(length / seed.length)).slice(0, length);
const APP = hex("711e9f4d", 64);
const DOCS = hex("4cce086b", 64);
const TOOLS = hex("4cce08ff", 64);
const project = (id, displayName, seed) =>
  ({ id, displayName, rootId: `root_${hex(seed, 32)}`, repositoryId: `repo_${hex(seed, 32)}` });
const PROJECTS = [project(DOCS, "docs", "b0"), project(TOOLS, "tools", "c0"), project(APP, "app", "a0")]
  .sort((one, other) => one.id.localeCompare(other.id));
const STOPPED = `agent-${hex("970661a0", 32)}`;

const checkout = (name, bytes, reclaim, reason = null) => ({
  path: `/work/app/.worktrees/${name}`, branch: name, main: false, buildOutputBytes: bytes,
  reclaim: { instance: { schemaVersion: 1, instanceToken: `dwt1_${name}`, canonicalPath: `/work/app/.worktrees/${name}` },
    branch: name, sizeBytes: bytes, hold: null, ...reclaim },
  reclaimReason: reason,
});

/** What `storage.inspect` answers for `projectId` among `projects`, or for
 * every project: the first repository's last worktree left unmeasured, so
 * text offers to measure it alone. */
function inspected(projectId, projects) {
  const app = {
    projects: projects.filter(({ id }) => id === APP),
    storage: {
      repositoryPath: "/work/app",
      volume: { id: "16777230", freeBytes: 40 * 1024 ** 3, totalBytes: 400 * 1024 ** 3 },
      checkouts: [
        { path: "/work/app", branch: "main", main: true, buildOutputBytes: 8 * 1024 ** 3, reclaim: null, reclaimReason: null },
        checkout("shipped", 3 * 1024 ** 3, {}, "merged"),
        checkout("held", 2 * 1024 ** 3, { hold: "in_use", heldBy: { agents: [{ agentId: STOPPED, name: "worker", stopped: true }], more: 0 } }),
      ],
      ...(projectId ? {} : { unmeasured: [{ path: "/work/app/.worktrees/late", branch: "late", main: false, buildOutputAtLeastBytes: 0 }] }),
    },
  };
  const docs = { projects: projects.filter(({ id }) => id !== APP), error: { code: "worktree_git_failed", message: "not a git repository" } };
  return { schemaVersion: 1, repositories: projectId ? [app] : [app, docs] };
}

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

const cli = resolve(import.meta.dirname, "../cli/dure.mjs");

function run(root, args, environment) {
  return new Promise((done, reject) => {
    const child = spawn(process.execPath, [cli, ...args], {
      env: { PATH: process.env.PATH, HOME: root, DURE_HOME: root, DURE_APP_CHANNEL: "stable",
        HMUX_DISCOVERY_ROOT: join(root, "discovery"), ...environment },
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("error", reject);
    child.on("close", (status) => done({ status, stdout, stderr }));
  });
}

/** Runs each command, in `environment`, against a backend with
 * `capabilities` that answers each request with `resultOf(request)`, and
 * returns what each printed, as `{ args, status, text }`, and the requests.
 * With `agents`, the app's Agent list holds them, read in full. */
async function withAnswers({ capabilities, resultOf, environment = {}, agents }, commands) {
  const root = mkdtempSync(join(tmpdir(), "dure-long-ids-"));
  roots.push(root);
  if (agents) writeRegistry(root, agents, null);
  const { profile, socketPath } = managedLocalCatalog(root, capabilities, { backendId: "fixture" });
  const backend = localBackendServer(profile, (request) => {
    const result = resultOf(request);
    if (result === undefined) throw new Error(`unexpected ${request.operation}`);
    return result;
  });
  await listen(backend.server, socketPath);
  try {
    const printed = [];
    for (const args of commands) {
      const { status, stdout, stderr } = await run(root, args, environment);
      printed.push({ args, status, text: `${stdout}${stderr}` });
    }
    return { printed, requests: backend.requests };
  } finally {
    await new Promise((done) => backend.server.close(done));
  }
}

/** The Run record of the stopped Agent that holds a worktree. */
const STOPPED_RUN = { agentId: STOPPED, operationId: `spawn-${hex("970661a0", 32)}`, name: "worker", providerId: "codex",
  workspaceId: "workspace-1", projectId: "app", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 };

/** The commands' text against a backend that registers `projects` and has
 * the stopped holder's Run record; with `app`, the app's Agent list is read
 * in full, so dure storage can name the holder by its 8 characters. */
const withBackend = (projects, commands, { app = false } = {}) => withAnswers({
  capabilities: ["projects.list", "projects.show", "storage.v1", "storage.time_limit.v1", "agent_spawn.list"],
  resultOf: ({ operation, body }) => {
    if (operation === "projects.list") return { schemaVersion: 1, complete: true, projects };
    if (operation === "projects.show") return { schemaVersion: 1, project: projects.find(({ id }) => id === body.projectId) };
    if (operation === "storage.inspect") return inspected(body.projectId, projects);
    if (operation === "agent_spawn.list") {
      return { schemaVersion: 1, nextCursor: null, runs: body.selector === STOPPED ? [STOPPED_RUN] : [] };
    }
    return undefined;
  },
  ...(app ? { agents: [] } : {}),
}, commands);

const longRuns = (text) => WHOLE_ON_PURPOSE.reduce((rest, pattern) => rest.replace(pattern, ""), text)
  .split("\n").filter((line) => LONG_RUN.test(line));

describe("text names every ID by its beginning, and --json keeps it whole", () => {
  const TEXT = [
    ["projects", "list"],
    ["projects", "show", "app"],
    ["projects", "show", "4cce086b"],
    ["storage"],
    ["storage", "--project", "app"],
    ["storage", "--project", APP],
    ["storage", "reclaim"],
    ["storage", "reclaim", "--project", "711e9f4d"],
    ["storage", "--project", "4cce08"],
    ["projects", "show", "4cce08"],
    // The catalog's backend generation is local-v1- and 32 hex characters.
    ["profiles", "show", "local"],
    ["backend", "reconcile"],
  ];

  it("prints no long run of hex or of letters and digits", async () => {
    const { printed } = await withBackend(PROJECTS, TEXT, { app: true });
    for (const { args, status, text } of printed) {
      // Those with 4cce08 are refusals that name each project that fits.
      expect(status === 0 || args.includes("4cce08"), `${args.join(" ")}\n${text}`).toBe(true);
      expect(longRuns(text), `dure ${args.join(" ")}`).toEqual([]);
    }
    // dure remove refuses a word that is both a name and a beginning, so the
    // stopped Agent that holds a worktree is removed by its beginning.
    expect(printed.find(({ args }) => args.join(" ") === "storage").text).toMatch(/dure remove 970661a0 --backend \S+/u);
  });

  it("says the same in --json with the whole IDs", async () => {
    const { printed } = await withBackend(PROJECTS, [["projects", "list", "--json"], ["storage", "--json"],
      ["profiles", "show", "local", "--json"]]);
    expect(JSON.parse(printed[0].text).projects.map(({ id }) => id)).toEqual(PROJECTS.map(({ id }) => id));
    expect(printed[1].text).toContain(APP);
    expect(printed[1].text).toContain(STOPPED);
    expect(printed[2].text).toContain(`local-v1-${"1".repeat(32)}`);
  });
});

describe("--project takes a project's name or the beginning of its ID", () => {
  it("sends the whole ID of the project a name or beginning selects", async () => {
    const { printed, requests } = await withBackend(PROJECTS, [
      ["storage", "--project", "app"], ["storage", "--project", "711e9f4d"], ["storage", "--project", APP],
      ["projects", "show", "tools"]]);
    expect(printed.map(({ status }) => status)).toEqual([0, 0, 0, 0]);
    expect(requests.filter(({ operation }) => operation !== "projects.list").map(({ operation, body }) =>
      [operation, body.projectId])).toEqual([
      ["storage.inspect", APP], ["storage.inspect", APP], ["storage.inspect", APP], ["projects.show", TOOLS]]);
  });

  it("names a project in a suggested command by its name, or by its ID where two share the name", async () => {
    const { printed: [unique] } = await withBackend(PROJECTS, [["storage"]]);
    expect(unique.text).toContain("Measure it alone: dure storage --project app --backend local");
    const twins = [...PROJECTS.filter(({ id }) => id !== DOCS), project(DOCS, "app", "b0")];
    const { printed: [shared] } = await withBackend(twins.sort((one, other) => one.id.localeCompare(other.id)), [["storage"]]);
    expect(shared.text).toContain("Measure it alone: dure storage --project 711e9f4d --backend local");
  });

  it("refuses a name or a beginning that fits several, naming each, and sends nothing for it", async () => {
    const twins = [...PROJECTS.filter(({ id }) => id !== DOCS), project(DOCS, "app", "b0")]
      .sort((one, other) => one.id.localeCompare(other.id));
    const { printed, requests } = await withBackend(twins, [
      ["storage", "--project", "app"], ["storage", "--project", "4cce08"], ["storage", "--project", "4cce08", "--json"],
      ["projects", "show", "app", "--json"]]);
    expect(printed[0]).toEqual({ args: ["storage", "--project", "app"], status: 2,
      text: "2 projects are named app. Retry with one of them:\n  4cce086b  app\n  711e9f4d  app\n" });
    expect(printed[1].status).toBe(2);
    expect(printed[1].text).toBe("2 projects begin with 4cce08. Retry with one of them:\n  4cce086b  app\n  4cce08ff  tools\n");
    expect(JSON.parse(printed[2].text).error.code).toBe("backend_projects_request_invalid");
    // --json says so in JSON, as for any other refusal.
    expect(printed[3].status).toBe(2);
    expect(JSON.parse(printed[3].text).error).toMatchObject({ code: "backend_projects_request_invalid",
      message: expect.stringMatching(/^2 projects are named app\./u) });
    expect(requests.map(({ operation }) => operation)).toEqual(["projects.list", "projects.list", "projects.list", "projects.list"]);
  });

  it("leaves a project that fits none to the backend, as before", async () => {
    const { requests } = await withBackend(PROJECTS, [["storage", "--project", "gone"]]);
    expect(requests.map(({ operation, body }) => [operation, body.projectId])).toEqual([
      ["projects.list", undefined], ["storage.inspect", "gone"]]);
  });
});

describe("dure send --to-client names computers, entries and agents by their beginnings", () => {
  const [DESK, LAPTOP, TOWER] = ["4cce086b", "4cce08ff", "711e9f4d"].map((seed) => hex(seed, 32));
  const ENTRY = hex("e1e1e1e1", 32);
  const SENDER = `agent-${hex("970661a0", 32)}`;
  const CLIENTS = [{ clientId: DESK, label: "desk" }, { clientId: LAPTOP, label: "laptop" }, { clientId: TOWER, label: "tower" }];
  /** A backend whose outbox `CLIENTS` read, which refuses a send that names
   * no computer or one it doesn't know, and the commands run inside the
   * agent SENDER. */
  const sent = (commands) => withAnswers({
    capabilities: ["client_outbox.v1"],
    environment: { DURE_AGENT_ID: SENDER },
    resultOf: ({ operation, body }) => {
      if (operation === "client_outbox.clients") return { schemaVersion: 1, clients: CLIENTS };
      if (operation !== "client_outbox.send") return undefined;
      const refused = (code) => new BackendTransportError("backend_transport_remote_error",
        { details: { code, disposition: "terminal" } });
      if (body.clientId === undefined) throw refused("client_outbox_client_ambiguous");
      if (!CLIENTS.some(({ clientId }) => clientId === body.clientId)) throw refused("client_outbox_client_unknown");
      return { schemaVersion: 1, entryId: ENTRY, clientId: body.clientId, state: "queued",
        waiting: { count: 2, oldestCreatedAtMs: 1 } };
    },
  }, commands);

  it("prints no long run of hex or of letters and digits", async () => {
    const { printed, requests } = await sent([
      ["send", "--to-client", SENDER, "--client", "711e9f", "hi"],
      ["send", "--to-client", "--via", "gpu-box", SENDER, "--client", TOWER, "hi"],
      ["send", "--to-client", "lead", "hi"],
      ["send", "--to-client", "lead", "--client", "4cce08", "hi"],
    ]);
    for (const { args, text } of printed) expect(longRuns(text), `dure ${args.join(" ")}`).toEqual([]);
    expect(printed[0].text).toMatch(/^Left for 970661a0 on computer 711e9f4d: entry e1e1e1e1, queued\./u);
    expect(printed[0].text).toContain("messages wait here for 970661a0");
    expect(printed[0].text).toContain("dure send --to-client --status e1e1e1e1.");
    expect(printed[1].text).toMatch(/^Left for 970661a0 on gpu-box, through computer 711e9f4d: entry e1e1e1e1, queued\./u);
    expect(printed[2].text).toContain('4cce086b ("desk"), 4cce08ff ("laptop"), 711e9f4d ("tower"). Name one with --client ID.');
    expect(printed[3].text).toContain("2 computers that take messages from this backend have IDs that begin with 4cce08: " +
      '4cce086b ("desk"), 4cce08ff ("laptop").');
    // The backend gets the whole ID of the computer a beginning selects, and nothing for one that fits several.
    expect(requests.filter(({ operation }) => operation === "client_outbox.send").map(({ body }) => body.clientId))
      .toEqual([TOWER, TOWER, undefined]);
  });

  it("says the same in --json with the whole IDs", async () => {
    const { printed: [report] } = await sent([["send", "--to-client", "lead", "--client", "711e9f", "--json", "hi"]]);
    expect(JSON.parse(report.text).receipt).toEqual({ schemaVersion: 1, entryId: ENTRY, clientId: TOWER, state: "queued",
      waiting: { count: 2, oldestCreatedAtMs: 1 } });
  });
});

describe("what text prints whole on purpose", () => {
  it("names a stopped holder whole where the app's Agent list can't be read", async () => {
    const { printed } = await withBackend(PROJECTS, [["storage"]]);
    expect(printed[0].status).toBe(0);
    expect(printed[0].text).toContain(`dure remove ${STOPPED} --backend `);
    expect(longRuns(printed[0].text)).toEqual([]);
  });

  it("names the runs list's next page by its whole cursor, and its Runs by name", async () => {
    // A full page of 64 Runs, whose last operation ID is the next page's cursor.
    const runs = Array.from({ length: 64 }, (_, index) => {
      const part = `${hex("5ca1ab1e", 30)}${index.toString(16).padStart(2, "0")}`;
      return { agentId: `agent-${part}`, operationId: `spawn-${part}`, name: `review-${index}`, providerId: "codex",
        workspaceId: `workspace-${part}`, projectId: "dure", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 };
    });
    const cursor = runs.at(-1).operationId;
    const { printed } = await withAnswers({ capabilities: ["agent_spawn.list"], resultOf: ({ operation }) =>
      (operation === "agent_spawn.list" ? { schemaVersion: 1, runs, nextCursor: cursor } : undefined) },
    [["runs", "list"]]);
    expect(printed[0].status, printed[0].text).toBe(0);
    expect(printed[0].text).toContain(`Next cursor: ${cursor}`);
    expect(longRuns(printed[0].text)).toEqual([]);
  });
});

describe("dure runtime get takes the beginning text shows", () => {
  // dure runtime names the Agent whole on its first line: switch, hibernate
  // and wake take whole IDs, fenced by the revision and operation get shows.
  const RUNTIME_FIRST_LINE = /^agent-[0-9a-f]{32}(?=: [a-z_]+)/u;
  const OTHER = `agent-${hex("970661ff", 32)}`;
  const RUNS = [STOPPED_RUN, { ...STOPPED_RUN, agentId: OTHER, operationId: `spawn-${hex("970661ff", 32)}` }];
  const withRuntime = (commands) => withAnswers({
    capabilities: ["agent_spawn.list", "agent_runtime.projection.inspect"],
    resultOf: ({ operation, body }) => {
      if (operation === "agent_spawn.list") {
        return { schemaVersion: 1, nextCursor: null, runs: RUNS.filter((entry) =>
          (body.selector === undefined || [entry.name, entry.agentId, entry.operationId].includes(body.selector)) &&
          (body.after === undefined || entry.operationId > body.after)) };
      }
      if (operation === "agent_runtime.projection.inspect") {
        return runtimeOf(body.agentId, { interactionProfile: "native_cli", sessionId: "session-1", workspaceId: "workspace-1" });
      }
      return undefined;
    },
  }, commands);

  it("names the Agents a beginning fits by their beginnings, and reads the one it selects", async () => {
    const { printed, requests } = await withRuntime([["runtime", "get", "970661"], ["runtime", "get", "970661a0"],
      ["runtime", "get", "970661", "--json"]]);
    expect(printed[0].status, printed[0].text).not.toBe(0);
    expect(printed[0].text).toMatch(/\n {4}dure runtime get 970661a0 --backend \S+\n {2}worker\tapp\tsucceeded\n {4}dure runtime get 970661ff --backend /u);
    expect(longRuns(printed[0].text)).toEqual([]);
    expect(printed[1].status, printed[1].text).toBe(0);
    expect(printed[1].text.startsWith(`${STOPPED}: stable`), printed[1].text).toBe(true);
    expect(longRuns(printed[1].text.replace(RUNTIME_FIRST_LINE, ""))).toEqual([]);
    expect(requests.filter(({ operation }) => operation === "agent_runtime.projection.inspect")
      .map(({ body }) => body.agentId)).toEqual([STOPPED]);
    expect(JSON.parse(printed[2].text).error.candidates.map(({ agentId }) => agentId)).toEqual([STOPPED, OTHER]);
  });
});
