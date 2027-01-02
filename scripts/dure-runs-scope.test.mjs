import { describe, expect, it, vi } from "vitest";
import {
  AGENT_SCOPE_CAPABILITY,
  formatRunScopeSummary,
  formatScopeCard,
  formatScopeHistory,
} from "../cli/lib/agent-scope.mjs";
import {
  collectRunsCommand,
  formatRunsCommand,
  parseRunsOptions,
  runsCommandExitCode,
} from "../cli/lib/runs-command.mjs";
import { handleMcpRequest } from "../cli/lib/orchestration-mcp-server.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const BASE_RECEIPT = succeededNativeReceipt();
const BASE_SESSION = BASE_RECEIPT.completed.find((s) => s.stage === "runtime_launch").evidence.session;
const LEAD_ID = BASE_RECEIPT.plan.agentId;
const PEER_ID = "agent-peer-22222222222222222222222222222222";
const OP_ID = BASE_RECEIPT.operationId;

function runEntry(overrides = {}) {
  return {
    agentId: LEAD_ID,
    operationId: OP_ID,
    name: "lead-agents",
    providerId: BASE_RECEIPT.plan.request.providerId,
    workspaceId: BASE_RECEIPT.plan.workspaceId,
    projectId: BASE_RECEIPT.plan.authority.projectId,
    launchState: BASE_RECEIPT.state,
    createdAtMs: BASE_RECEIPT.createdAtMs,
    updatedAtMs: BASE_RECEIPT.updatedAtMs,
    ...overrides,
  };
}

function card(revision, overrides = {}) {
  return {
    schemaVersion: 1,
    agentId: LEAD_ID,
    revision,
    objective: "Own area triage and coordination",
    mayDecide: ["Split issues into slices"],
    mustNotDo: ["Merge changes outside this area"],
    ownerQuotes: [
      {
        text: "You own area triage now",
        context: "owner chat",
        recordedAtMs: 1_700_000_000_000,
      },
    ],
    changeNote: "Initial charter",
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000 + revision * 1_000,
    ...overrides,
  };
}

function makeFixture({
  capabilities = [
    AGENT_SCOPE_CAPABILITY,
    "agent_spawn.list",
    "agent_runtime.projection.inspect",
    "agent_manager.v1",
  ],
  transport = { kind: "local" },
  registry = {
    agents: [
      {
        id: LEAD_ID,
        name: "lead-agents",
        provider: BASE_RECEIPT.plan.request.providerId,
        sessionId: BASE_SESSION.sessionId,
      },
    ],
  },
  environment = {},
  onRequest,
} = {}) {
  const sent = [];
  const profile = {
    id: transport.kind === "ssh" ? "team" : "local",
    transport,
    expected: { capabilities },
  };
  const backend = { profile, transportOptions: undefined };
  const requestBackend = vi.fn(async (_profile, request) => {
    sent.push(request);
    if (onRequest) {
      const answer = await onRequest(request);
      if (answer !== undefined) return answer;
    }
    if (request.operation === "agent_spawn.list") {
      return {
        backend: profile.id,
        result: { schemaVersion: 1, runs: [runEntry()], nextCursor: null },
      };
    }
    if (request.operation === "agent_spawn.status") {
      return { result: { schemaVersion: 1, receipt: BASE_RECEIPT } };
    }
    if (request.operation === "agent_runtime.projection.inspect") {
      return {
        result: {
          schemaVersion: 1,
          state: "stable",
          receipt: {
            schemaVersion: 1,
            agentId: LEAD_ID,
            selectionRevision: 1,
            providerId: BASE_RECEIPT.plan.request.providerId,
            executionProfile: BASE_RECEIPT.plan.request.executionProfile,
            permissionMode: BASE_RECEIPT.plan.request.permissionMode,
            authority: {
              interactionProfile: "native_cli",
              authority: {
                ...BASE_SESSION,
                runtimeWorkspaceId: BASE_RECEIPT.plan.workspaceId,
                binding: {
                  agentId: LEAD_ID,
                  sessionId: BASE_SESSION.sessionId,
                  runtimeKindId: "runtime.hmux",
                },
              },
            },
          },
          projectionContext: {
            schemaVersion: 1,
            identity: { kind: "registered" },
            agent: {
              agentId: LEAD_ID,
              providerId: BASE_RECEIPT.plan.request.providerId,
              workspaceId: BASE_RECEIPT.plan.workspaceId,
            },
            workspace: {
              workspaceId: BASE_RECEIPT.plan.workspaceId,
              projectId: BASE_RECEIPT.plan.authority.projectId,
              rootPath: "/repo",
            },
            project: {
              projectId: BASE_RECEIPT.plan.authority.projectId,
              rootPath: "/repo",
            },
          },
        },
      };
    }
    if (request.operation === "agent_manager.links") {
      return { result: { schemaVersion: 1, links: [] } };
    }
    throw new Error(`unexpected operation: ${request.operation}`);
  });
  return {
    sent,
    backend,
    requestBackend,
    run: async (args, extra = {}) => {
      const opts = parseRunsOptions(args);
      const report = await collectRunsCommand({
        opts,
        resolveBackend: async () => backend,
        resolveAppBackend: async () => backend,
        requestBackend,
        loadRegistry: () => registry,
        environment,
        ...extra,
      });
      return { report, text: formatRunsCommand(report), exitCode: runsCommandExitCode(report) };
    },
  };
}

describe("dure runs scope", () => {
  it("parses show, shortcut, history, and set forms and rejects conflicting flags", () => {
    expect(parseRunsOptions(["scope"])).toMatchObject({
      action: "scope",
      scope: { subaction: "show", selector: undefined },
    });
    expect(parseRunsOptions(["scope", "lead-agents", "--revision", "2", "--json"])).toMatchObject({
      action: "scope",
      json: true,
      scope: { subaction: "show", selector: "lead-agents", revision: 2 },
    });
    expect(parseRunsOptions(["scope", "history", "lead-agents", "--before-revision", "4", "--limit", "10"])).toMatchObject({
      action: "scope",
      scope: { subaction: "history", selector: "lead-agents", beforeRevision: 4, limit: 10 },
    });
    expect(parseRunsOptions(["scope", "lead-agents", "history"])).toMatchObject({
      action: "scope",
      scope: { subaction: "history", selector: "lead-agents" },
    });
    expect(
      parseRunsOptions([
        "scope",
        "set",
        "lead-agents",
        "--objective",
        "Own area",
        "--add-may-decide",
        "Split issues",
        "--add-quote",
        "Take it",
        "--quote-context",
        "owner chat",
        "--note",
        "Init",
      ]),
    ).toMatchObject({
      action: "scope",
      scope: {
        subaction: "set",
        selector: "lead-agents",
        objective: "Own area",
        addMayDecide: ["Split issues"],
        addQuote: ["Take it"],
        quoteContext: "owner chat",
        note: "Init",
      },
    });

    // Rejects conflicting flags and invalid inputs.
    expect(() => parseRunsOptions(["scope", "set", "lead-agents"])).toThrow(/needs --file PATH or at least one field/u);
    expect(() =>
      parseRunsOptions(["scope", "set", "lead-agents", "--may-decide", "a", "--add-may-decide", "b"]),
    ).toThrow(/cannot be combined/u);
    expect(() =>
      parseRunsOptions(["scope", "set", "lead-agents", "--file", "card.json", "--objective", "x"]),
    ).toThrow(/cannot be combined/u);
    expect(() =>
      parseRunsOptions(["scope", "set", "lead-agents", "--objective", "x", "--quote-context", "ctx"]),
    ).toThrow(/exactly one --quote or --add-quote/u);
    expect(() => parseRunsOptions(["scope", "show", "lead-agents", "--objective", "x"])).toThrow(
      /goes only with dure runs scope set/u,
    );
    expect(() => parseRunsOptions(["scope", "history", "lead-agents", "--limit", "101"])).toThrow(
      /1 to 100/u,
    );

    // Leading shared flags before `scope` parse cleanly, and empty idempotency-key throws typed usage error.
    expect(parseRunsOptions(["--json", "scope", "lead-agents"])).toMatchObject({
      action: "scope",
      json: true,
      scope: { subaction: "show", selector: "lead-agents" },
    });
    expect(
      parseRunsOptions(["--backend", "team", "--json", "scope", "set", "lead-agents", "--objective", "Own area"]),
    ).toMatchObject({
      action: "scope",
      backend: "team",
      backendSpecified: true,
      json: true,
      scope: { subaction: "set", selector: "lead-agents", objective: "Own area" },
    });
    expect(parseRunsOptions(["--backend=team", "scope", "history", "lead-agents"])).toMatchObject({
      action: "scope",
      backend: "team",
      backendSpecified: true,
      scope: { subaction: "history", selector: "lead-agents" },
    });
    try {
      parseRunsOptions([
        "scope",
        "set",
        "lead-agents",
        "--objective",
        "x",
        "--expected-revision",
        "0",
        "--idempotency-key",
        "",
      ]);
      expect.unreachable("expected empty --idempotency-key to throw");
    } catch (error) {
      expect(error.code).toBe("runs_request_invalid");
      expect(error.message).toMatch(/--idempotency-key needs a nonempty key/u);
    }
    expect(() =>
      parseRunsOptions(["scope", "set", "lead-agents", "--objective", "x", "--idempotency-key", "k1"]),
    ).toThrow(/--idempotency-key requires --expected-revision/u);
    expect(() =>
      parseRunsOptions([
        "scope",
        "set",
        "lead-agents",
        "--add-may-decide",
        "Split",
        "--expected-revision",
        "1",
        "--idempotency-key",
        "k1",
      ]),
    ).toThrow(/--idempotency-key cannot be combined with --add-may-decide/u);
  });

  it("lets an agent read its own scope card without naming itself, and peers read by name", async () => {
    const rev2 = card(2, { objective: "Own area triage and feedback triage" });
    const f = makeFixture({
      environment: { DURE_AGENT_ID: LEAD_ID },
      onRequest: (request) => {
        if (request.operation === "agent_scope.get") {
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: rev2 } };
        }
        return undefined;
      },
    });

    // Self-lookup inside agent tool shell.
    const selfRes = await f.run(["scope"]);
    expect(selfRes.report.ok).toBe(true);
    expect(selfRes.report.scope).toEqual(rev2);
    expect(selfRes.text).toContain("scope card (revision 2");
    expect(selfRes.text).toContain("Objective: Own area triage and feedback triage");
    expect(selfRes.text).toContain("May decide:");
    expect(selfRes.text).toContain("Must not do:");
    expect(selfRes.text).toContain("Owner's words, as recorded on this card:");
    expect(selfRes.text).toContain("Change note: Initial charter");
    expect(selfRes.text).toContain(
      "Note: a scope card is no approval for money, limits, credentials, or wider permissions.",
    );

    // Peer reading by name with --revision 1.
    const peerFixture = makeFixture({
      environment: { DURE_AGENT_ID: PEER_ID },
      onRequest: (request) => {
        if (request.operation === "agent_scope.get") {
          expect(request.body).toEqual({ schemaVersion: 1, agentId: LEAD_ID, revision: 1 });
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: card(1) } };
        }
        return undefined;
      },
    });
    const peerRes = await peerFixture.run(["scope", "lead-agents", "--revision", "1"]);
    expect(peerRes.report.ok).toBe(true);
    expect(peerRes.report.scope.revision).toBe(1);
  });

  it("requires an agent selector when run outside an agent session", async () => {
    const f = makeFixture({ environment: {} });
    const res = await f.run(["scope"]);
    expect(res.report.ok).toBe(false);
    expect(res.report.error.code).toBe("runs_request_invalid");
    expect(res.text).toContain("outside an agent session");
  });

  it("merges incremental owner edits onto the current revision and preserves quote timestamps", async () => {
    const rev1 = card(1);
    let capturedPut;
    const f = makeFixture({
      onRequest: (request) => {
        if (request.operation === "agent_scope.get") {
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: rev1 } };
        }
        if (request.operation === "agent_scope.put") {
          capturedPut = request.body;
          return {
            result: {
              schemaVersion: 1,
              scope: card(2, {
                objective: request.body.objective,
                mayDecide: request.body.mayDecide,
                mustNotDo: request.body.mustNotDo,
                ownerQuotes: request.body.ownerQuotes.map((q) => ({
                  ...q,
                  recordedAtMs: q.recordedAtMs ?? 1_700_000_005_000,
                })),
                changeNote: request.body.changeNote,
              }),
            },
          };
        }
        return undefined;
      },
    });

    const res = await f.run([
      "scope",
      "set",
      "lead-agents",
      "--add-may-decide",
      "Accept reassigned feedback",
      "--remove-must-not-do",
      "Merge changes outside this area",
      "--add-quote",
      "Feedback triage belongs to you now",
      "--quote-context",
      "owner ruling",
      "--note",
      "Reassigned feedback triage",
    ]);
    expect(res.report.ok).toBe(true);
    expect(capturedPut).toMatchObject({
      schemaVersion: 1,
      agentId: LEAD_ID,
      expectedRevision: 1,
      objective: rev1.objective,
      mayDecide: ["Split issues into slices", "Accept reassigned feedback"],
      mustNotDo: [],
      ownerQuotes: [
        { text: "You own area triage now", context: "owner chat", recordedAtMs: 1_700_000_000_000 },
        { text: "Feedback triage belongs to you now", context: "owner ruling" },
      ],
      changeNote: "Reassigned feedback triage",
    });
    expect(capturedPut.caller).toBeUndefined();
    expect(capturedPut.by).toBeUndefined();
  });

  it("loads a full scope card from JSON via --file and overrides changeNote with --note", async () => {
    let capturedPut;
    const f = makeFixture({
      onRequest: (request) => {
        if (request.operation === "agent_scope.get") {
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: null } };
        }
        if (request.operation === "agent_scope.put") {
          capturedPut = request.body;
          return {
            result: {
              schemaVersion: 1,
              scope: card(1, {
                objective: request.body.objective,
                mayDecide: request.body.mayDecide,
                mustNotDo: request.body.mustNotDo,
                ownerQuotes: request.body.ownerQuotes.map((q) => ({
                  ...q,
                  recordedAtMs: q.recordedAtMs ?? 1_700_000_000_000,
                })),
                changeNote: request.body.changeNote,
              }),
            },
          };
        }
        return undefined;
      },
    });
    const { mkdtempSync, writeFileSync, rmSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const { join } = await import("node:path");
    const dir = mkdtempSync(join(tmpdir(), "dure-scope-test-"));
    try {
      const cardPath = join(dir, "scope.json");
      writeFileSync(
        cardPath,
        JSON.stringify({
          objective: "Own agents and feedback triage",
          mayDecide: ["Split issues"],
          mustNotDo: ["Change mobile code"],
          ownerQuotes: [{ text: "Own feedback triage now", context: "owner chat" }],
          changeNote: "From file",
        }),
      );
      const res = await f.run(["scope", "set", "lead-agents", "--file", cardPath, "--note", "CLI note"]);
      expect(res.report.ok).toBe(true);
      expect(capturedPut).toMatchObject({
        agentId: LEAD_ID,
        expectedRevision: 0,
        objective: "Own agents and feedback triage",
        mayDecide: ["Split issues"],
        mustNotDo: ["Change mobile code"],
        ownerQuotes: [{ text: "Own feedback triage now", context: "owner chat" }],
        changeNote: "CLI note",
      });

      const badPath = join(dir, "bad.json");
      writeFileSync(badPath, JSON.stringify({ objective: "ok", extraField: true }));
      const callsBefore = f.sent.filter((req) => req.operation === "agent_scope.get").length;
      const bad = await f.run(["scope", "set", "lead-agents", "--file", badPath]);
      expect(bad.report.ok).toBe(false);
      expect(bad.report.error.code).toBe("runs_request_invalid");
      expect(bad.text).toContain("Unknown field");
      // Local file validation runs before any agent_scope.get RPC.
      expect(f.sent.filter((req) => req.operation === "agent_scope.get").length).toBe(callsBefore);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("refuses creating rev 1 without --objective and forwards agent caller markers so backend refuses edits", async () => {
    const f = makeFixture({
      environment: { DURE_AGENT_ID: LEAD_ID },
      transport: { kind: "ssh" },
      onRequest: (request) => {
        if (request.operation === "agent_scope.get") {
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: null } };
        }
        if (request.operation === "agent_scope.put") {
          expect(request.body.by).toBe("agent");
          throw new BackendTransportError("backend_transport_remote_error", {
            details: { code: "agent_scope_owner_only", disposition: "terminal" },
          });
        }
        return undefined;
      },
    });

    const missingObjective = await f.run(["scope", "set", "lead-agents", "--add-may-decide", "Split"]);
    expect(missingObjective.report.ok).toBe(false);
    expect(missingObjective.report.error.code).toBe("runs_request_invalid");
    expect(missingObjective.text).toContain("Supply --objective TEXT");

    const res = await f.run(["scope", "set", "lead-agents", "--objective", "Self-edit"], {
      callerBackend: async () => null,
    });
    expect(res.report.ok).toBe(false);
    expect(res.report.error.code).toBe("agent_scope_owner_only");
    expect(res.text).toContain("Only the owner can edit a Run's scope card");
  });

  it("prints paginated revision history and summarizes scope on dure runs show", async () => {
    const rev2 = card(2, {
      objective: "Own area triage and feedback triage",
      changeNote: "Added feedback triage",
    });
    const rev1 = card(1);
    const f = makeFixture({
      onRequest: (request) => {
        if (request.operation === "agent_scope.history") {
          return {
            result: {
              schemaVersion: 1,
              agentId: LEAD_ID,
              currentRevision: 2,
              revisions: [rev2],
              hasMore: true,
              nextBeforeRevision: 2,
            },
          };
        }
        if (request.operation === "agent_scope.get") {
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: rev2 } };
        }
        return undefined;
      },
    });

    const historyRes = await f.run(["scope", "history", "lead-agents", "--limit", "1"]);
    expect(historyRes.report.ok).toBe(true);
    expect(historyRes.text).toContain("scope card history (current revision 2, showing 1)");
    expect(historyRes.text).toContain("rev 2");
    expect(historyRes.text).toContain("Owner's words, as recorded on this card (1):");
    expect(historyRes.text).toContain(
      "Note: a scope card is no approval for money, limits, credentials, or wider permissions.",
    );
    expect(historyRes.text).toContain("Added feedback triage");
    expect(historyRes.text).toContain("--before-revision 2");

    const showRes = await f.run(["show", "lead-agents"]);
    expect(showRes.report.ok).toBe(true);
    expect(showRes.report.scope).toEqual(rev2);
    expect(showRes.text).toContain("Scope (rev 2): Own area triage and feedback triage");
    expect(showRes.text).toContain("1 may decide, 1 must not do, 1 owner quote");
    expect(showRes.text).toContain("dure runs scope show lead-agents");

    // Formatting helpers handle empty/absent scope cleanly.
    expect(formatRunScopeSummary(null, { selector: "lead-agents" })).toEqual([]);
    expect(formatScopeCard(null, { name: "lead-agents", selector: "lead-agents" }).join("\n")).toContain(
      "no scope card recorded",
    );
    expect(
      formatScopeHistory(
        { schemaVersion: 1, agentId: LEAD_ID, currentRevision: 0, revisions: [], hasMore: false },
        { name: "lead-agents", selector: "lead-agents" },
      ).join("\n"),
    ).toContain("no scope card revisions recorded");

    // Out-of-Date-range timestamps format as numeric strings instead of throwing RangeError.
    const hugeTs = 8_640_000_000_000_001;
    expect(
      formatScopeCard(
        card(1, {
          updatedAtMs: hugeTs,
          ownerQuotes: [{ text: "Far future quote", recordedAtMs: hugeTs }],
        }),
        { name: "lead-agents", selector: "lead-agents" },
      ).join("\n"),
    ).toContain(String(hugeTs));
  });

  it("preserves set flags in ambiguous selector retry commands and maps conflict codes", async () => {
    const f = makeFixture({
      onRequest: (request) => {
        if (request.operation === "agent_spawn.list") {
          return {
            backend: "local",
            result: {
              schemaVersion: 1,
              runs: [
                runEntry({ agentId: LEAD_ID, operationId: OP_ID, projectId: "project-a" }),
                runEntry({
                  agentId: PEER_ID,
                  operationId: "spawn-peer-22222222222222222222222222222222",
                  projectId: "project-b",
                }),
              ],
              nextCursor: null,
            },
          };
        }
        return undefined;
      },
    });
    const ambiguous = await f.run([
      "scope",
      "set",
      "lead-agents",
      "--objective",
      "Own area",
      "--add-may-decide",
      "Split issues",
      "--note",
      "Init",
      "--expected-revision",
      "1",
    ]);
    expect(ambiguous.report.ok).toBe(false);
    const retries = ambiguous.report.error.candidates.map((c) => c.retry);
    expect(retries).toHaveLength(2);
    for (const argv of retries) {
      expect(argv).toContain("--objective");
      expect(argv).toContain("Own area");
      expect(argv).toContain("--add-may-decide");
      expect(argv).toContain("Split issues");
      expect(argv).toContain("--note");
      expect(argv).toContain("Init");
      expect(argv).toContain("--expected-revision");
      expect(argv).toContain("1");
    }
    expect(ambiguous.text).toContain("--expected-revision 1");

    const conflictFixture = makeFixture({
      onRequest: (request) => {
        if (request.operation === "agent_scope.get") {
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: card(1) } };
        }
        if (request.operation === "agent_scope.put") {
          throw new BackendTransportError("backend_transport_remote_error", {
            details: { code: "request_conflict", disposition: "terminal" },
          });
        }
        return undefined;
      },
    });
    const conflicted = await conflictFixture.run(["scope", "set", "lead-agents", "--objective", "Updated"]);
    expect(conflicted.report.ok).toBe(false);
    expect(conflicted.report.error.code).toBe("request_conflict");
    expect(conflicted.text).toContain("Read the latest revision");
  });

  it("fails closed on partial agent environment variables and degrades cleanly on older backends", async () => {
    let sawByAgent = false;
    const partialEnvFixture = makeFixture({
      environment: { HMUX_SESSION_ID: "session-only-no-workspace" },
      onRequest: (request) => {
        if (request.operation === "agent_scope.get") {
          return { result: { schemaVersion: 1, agentId: LEAD_ID, scope: null } };
        }
        if (request.operation === "agent_scope.put") {
          sawByAgent = request.body.by === "agent";
          throw new BackendTransportError("backend_transport_remote_error", {
            details: { code: "agent_scope_owner_only", disposition: "terminal" },
          });
        }
        return undefined;
      },
    });
    const partialRes = await partialEnvFixture.run(["scope", "set", "lead-agents", "--objective", "Blocked"]);
    expect(sawByAgent).toBe(true);
    expect(partialRes.report.ok).toBe(false);
    expect(partialRes.report.error.code).toBe("agent_scope_owner_only");

    // Older backend without agent_scope.v1: `show` succeeds without scope; `scope` reports unsupported.
    const oldFixture = makeFixture({
      capabilities: ["agent_spawn.list", "agent_runtime.projection.inspect", "agent_manager.v1"],
    });
    const showOld = await oldFixture.run(["show", "lead-agents"]);
    expect(showOld.report.ok).toBe(true);
    expect(showOld.report.scope).toBeUndefined();
    expect(oldFixture.sent.some((req) => req.operation === "agent_scope.get")).toBe(false);

    const scopeOld = await oldFixture.run(["scope", "lead-agents"]);
    expect(scopeOld.report.ok).toBe(false);
    expect(scopeOld.report.error.code).toBe("backend_capability_unsupported");
    expect(scopeOld.report.error.details.capability).toBe(AGENT_SCOPE_CAPABILITY);
    expect(scopeOld.text).toContain("can't read or edit a Run's scope card");
  });

  it("exposes read-only agent_scope_get and agent_scope_history over MCP with automatic self-caller", async () => {
    const rev1 = card(1);
    const request = vi.fn(async (_endpoint, envelope) => {
      if (envelope.method === "agent_scope.get") {
        return {
          apiVersion: "dure.orchestration/v1",
          method: "agent_scope.get",
          receipt: { schemaVersion: 1, agentId: LEAD_ID, scope: rev1 },
        };
      }
      if (envelope.method === "agent_scope.history") {
        return {
          apiVersion: "dure.orchestration/v1",
          method: "agent_scope.history",
          receipt: {
            schemaVersion: 1,
            agentId: LEAD_ID,
            currentRevision: 1,
            revisions: [rev1],
            hasMore: false,
          },
        };
      }
      throw new Error(`unexpected method: ${envelope.method}`);
    });

    // Tool descriptions explicitly state that scope cards grant no approval and frame quotes accurately.
    const listed = await handleMcpRequest({ jsonrpc: "2.0", id: 0, method: "tools/list", params: {} });
    for (const toolName of ["agent_scope_get", "agent_scope_history"]) {
      const tool = listed.tools.find((entry) => entry.name === toolName);
      expect(tool).toBeDefined();
      expect(tool.description).toContain(
        "A scope card is no approval for money, limits, credentials, or wider permissions.",
      );
      expect(tool.description).toContain("owner's words, as recorded on this card");
    }

    // Self-read omits agentId -> MCP attaches caller from environment.
    const selfGet = await handleMcpRequest(
      {
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name: "agent_scope_get", arguments: { body: { schemaVersion: 1 } } },
      },
      { DURE_BACKEND_PROFILE: "local", DURE_AGENT_ID: LEAD_ID },
      { request },
    );
    expect(request.mock.calls[0][1]).toMatchObject({
      method: "agent_scope.get",
      body: { schemaVersion: 1, caller: { agentId: LEAD_ID } },
    });
    expect(selfGet.structuredContent.receipt.scope).toEqual(rev1);

    // Peer history read passes explicit agentId without overriding with self caller.
    const peerHistory = await handleMcpRequest(
      {
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: {
          name: "agent_scope_history",
          arguments: { body: { schemaVersion: 1, agentId: LEAD_ID, limit: 10 } },
        },
      },
      { DURE_BACKEND_PROFILE: "local", DURE_AGENT_ID: PEER_ID },
      { request },
    );
    expect(request.mock.calls[1][1]).toMatchObject({
      method: "agent_scope.history",
      body: { schemaVersion: 1, agentId: LEAD_ID, limit: 10 },
    });
    expect(peerHistory.structuredContent.receipt.revisions).toEqual([rev1]);

    // No write MCP tool exists.
    await expect(
      handleMcpRequest(
        {
          jsonrpc: "2.0",
          id: 3,
          method: "tools/call",
          params: { name: "agent_scope_put", arguments: { body: { schemaVersion: 1 } } },
        },
        { DURE_BACKEND_PROFILE: "local", DURE_AGENT_ID: LEAD_ID },
        { request },
      ),
    ).rejects.toThrow(/unsupported orchestration tool: agent_scope_put/u);
  });
});
