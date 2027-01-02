import { describe, expect, it, vi } from "vitest";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { runDestination } from "../cli/lib/agent-run.mjs";
import { cloudRunProblem } from "../cli/lib/agent-start-query.mjs";
import { BackendTransportError, remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import {
  AGENT_SPAWN_QUEUE_CAPABILITY,
  AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY,
  enqueueAgentRun,
  enqueueAgentRunWhenMemoryShort,
  formatMemoryWaitLine,
  formatQueuedRun,
  formatQueueWaitReason,
  formatRunsQueueCommand,
  maybeQueueAgentRun,
} from "../cli/lib/run-queue.mjs";
import { RUN_HELP } from "../cli/lib/agent-run-help.mjs";
import { spawnReuseProblem } from "../cli/lib/run-usage.mjs";
import {
  RUNS_HELP,
  collectRunsCommand,
  formatRunsCommand,
  parseRunsOptions,
  runsCommandExitCode,
} from "../cli/lib/runs-command.mjs";

const queueBackend = (capabilities = [AGENT_SPAWN_QUEUE_CAPABILITY]) => ({
  profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
  transportOptions: {},
});

describe("dure run --when-room", () => {
  it("parses --when-room and refuses it with cloud options, hand-off or Auto with a fixed account", () => {
    const opts = parseOpts(["--when-room", "--provider", "codex", "Audit logs"], { run: true });
    expect(opts.whenRoom).toBe(true);
    expect(cloudRunProblem("codex", opts)).toBeUndefined();
    expect(cloudRunProblem("codex", { whenRoom: true, cloud: true })).toMatch(/--when-room.*--cloud/);
    expect(cloudRunProblem("codex", { whenRoom: true, cloudIfPossible: true })).toMatch(/--when-room.*--cloud-if-possible/);
    expect(cloudRunProblem("codex", { whenRoom: true, issue: "4858" })).toBeUndefined();
    expect(cloudRunProblem("codex", { whenRoom: true, handOff: true })).toMatch(/--hand-off without --when-room/);
    expect(cloudRunProblem("auto", { whenRoom: true })).toBeUndefined();
    expect(cloudRunProblem("auto", { whenRoom: true, account: "work" })).toMatch(/specific account/);
  });

  it("only assigns queued issues on a backend that records them", async () => {
    const capability = "work_claim.progress.v1";
    const requestBackend = vi.fn(async () => ({ result: { item: {} } }));
    const input = { projectPath: "/repo", providerId: "codex", issue: "5212",
      prompt: "Work", idempotencyKey: "run-issue", requestBackend };
    const old = await enqueueAgentRun({ ...input, backend: queueBackend() });
    expect(old.ok).toBe(false);
    expect(old.error.message).toMatch(/--issue without --when-room/);
    expect(requestBackend).not.toHaveBeenCalled();
    const backend = queueBackend([AGENT_SPAWN_QUEUE_CAPABILITY, capability]);
    expect((await enqueueAgentRun({ ...input, backend })).ok).toBe(true);
    expect(requestBackend).toHaveBeenCalledWith(backend.profile, expect.objectContaining({
      requiredCapabilities: [AGENT_SPAWN_QUEUE_CAPABILITY, capability],
      body: expect.objectContaining({ issue: "5212" }),
    }));
  });

  it.each(["cline", "oh-my-pi"])("only queues an explicit %s approval choice on a capable backend", async (providerId) => {
    const capability = "agent_spawn.command_approval.v1";
    const requestBackend = vi.fn(async () => ({ result: { item: { queueId: "queued" } } }));
    const start = (offered, permissionOverride) => enqueueAgentRun({
      projectPath: "/repo", providerId, prompt: "Check", idempotencyKey: "start-choice",
      permissionOverride, backend: queueBackend([AGENT_SPAWN_QUEUE_CAPABILITY, ...offered]), requestBackend,
    });
    const refused = await start([], "require_approvals");
    expect(refused.error.message).toContain("leave out --permission-override");
    expect(requestBackend).not.toHaveBeenCalled();
    await start([]);
    await start([capability], "require_approvals");
    expect(requestBackend.mock.calls[0][1].requiredCapabilities).not.toContain(capability);
    expect(requestBackend.mock.calls[1][1].requiredCapabilities).toContain(capability);
    expect(requestBackend.mock.calls[1][1].body.start.permissionOverride).toBe("require_approvals");
  });

  it("enqueues a start and formats lowercase text after the colon", async () => {
    const requestBackend = vi.fn(async (_profile, envelope) => {
      expect(envelope.operation).toBe("agent_spawn.queue.enqueue");
      expect(envelope.requiredCapabilities).toEqual([AGENT_SPAWN_QUEUE_CAPABILITY]);
      expect(envelope.body).toMatchObject({
        schemaVersion: 1,
        idempotencyKey: "run-abc",
        notify: "attention",
        noRecovery: true,
        ephemeral: true,
        start: {
          schemaVersion: 1,
          idempotencyKey: "run-abc",
          providerId: "claude",
          note: "Write migration tests",
          place: { kind: "registered_path", path: "/repo" },
          permissionOverride: "auto_edit",
          accountChoice: "fixed",
        },
      });
      expect(envelope.body.start).not.toHaveProperty("prepareOnly");
      return {
        result: {
          schemaVersion: 1,
          item: {
            queueId: "queue-8f2a1c000001",
            position: 3,
            waitReason: { kind: "computer_busy", workingAgents: 4, maxWorking: 4 },
          },
          room: { workingAgents: 4, maxWorking: 4, configuredMaxWorking: null, autoMaxWorking: 4, loadLevel: "normal" },
        },
      };
    });

    const report = await enqueueAgentRun({
      projectPath: "/repo",
      providerId: "claude",
      permissionOverride: "auto_edit",
      executionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "gen-1" },
      notify: "attention",
      noRecovery: true,
      ephemeral: true,
      prompt: "Write migration tests",
      idempotencyKey: "run-abc",
      backend: queueBackend(),
      requestBackend,
    });
    expect(report.ok).toBe(true);
    expect(formatQueuedRun(report)).toBe(
      "queued #3 (queue-8f2a1c000001): waits for room on this computer (4 of 4 working): start it now with dure runs queue start queue-8f2a1c000001, or raise the limit with dure runs queue limit",
    );
  });

  it("refuses cross-backend remote parent cleanly instead of dropping local parent links", async () => {
    const requestBackend = vi.fn();
    const report = await enqueueAgentRun({
      projectPath: "/repo",
      providerId: "claude",
      parent: { clientId: "client-0123456789abcdef", agentId: "agent-parent-1" },
      prompt: "Remote child work",
      idempotencyKey: "run-remote-parent",
      backend: queueBackend(),
      requestBackend,
    });
    expect(report.ok).toBe(false);
    expect(report.error.code).toBe("agent_spawn_request_invalid");
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("drops native_cli pin when chatFallback is set for an SSH backend", async () => {
    const requestBackend = vi.fn(async (_profile, envelope) => {
      expect(envelope.body.start).not.toHaveProperty("interactionPreference");
      return {
        result: {
          schemaVersion: 1,
          item: { queueId: "queue-ssh00001", position: 1, waitReason: null },
        },
      };
    });
    const sshBackend = {
      ...queueBackend(),
      profile: {
        ...queueBackend().profile,
        id: "ssh-1",
        transport: { kind: "ssh" },
      },
    };
    const report = await enqueueAgentRun({
      projectPath: "/repo",
      providerId: "claude",
      interactionPreference: "native_cli",
      chatFallback: true,
      prompt: "Run on remote server",
      idempotencyKey: "run-ssh-fallback",
      backend: sshBackend,
      requestBackend,
    });
    expect(report.ok).toBe(true);
  });

  it("refuses --when-room with Auto and an account without enqueuing", async () => {
    const requestBackend = vi.fn();
    const report = await enqueueAgentRun({
      projectPath: "/repo",
      providerId: "auto",
      executionProfile: { kind: "provider_default" },
      prompt: "Check CI",
      idempotencyKey: "run-auto",
      backend: queueBackend(),
      requestBackend,
    });
    expect(report.ok).toBe(false);
    expect(report.error.code).toBe("agent_spawn_request_invalid");
    expect(report.error.message).toMatch(/specific account/);
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("refuses older backends that do not advertise agent_spawn.queue.v1", async () => {
    const requestBackend = vi.fn();
    const report = await enqueueAgentRun({
      projectPath: "/repo",
      providerId: "claude",
      prompt: "Do work",
      idempotencyKey: "run-old",
      backend: queueBackend([]),
      requestBackend,
    });
    expect(report.ok).toBe(false);
    expect(report.error).toMatchObject({
      code: "backend_capability_unsupported",
      details: { capability: AGENT_SPAWN_QUEUE_CAPABILITY },
    });
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("prioritizes memory and load over the working limit and handles missing counts", () => {
    const busy = { kind: "computer_busy", workingAgents: 8, maxWorking: 8 };
    expect(formatQueueWaitReason({ ...busy, memoryCritical: true })).toBe("waits for free memory on this computer");
    expect(formatQueueWaitReason({ ...busy, loadCritical: true })).toBe("waits until this computer is less busy");
    expect(formatQueueWaitReason({ ...busy, memoryCritical: true, loadCritical: true }, { host: "build-box" }))
      .toBe("waits for free memory on build-box");
    expect(formatQueueWaitReason({ ...busy, maxWorking: null }, { host: "build-box" })).toBe("waits for room on build-box");
    expect(formatQueueWaitReason({ ...busy, workingAgents: "8" })).toBe("waits for room on this computer");
  });

  it("names the working limit and both commands with the queue ID or a placeholder", () => {
    const reason = { kind: "computer_busy", workingAgents: 8, maxWorking: 8 };
    expect(formatQueueWaitReason(reason, { queueId: " queue-1 ", backendId: "local" })).toBe(
      "waits for room on this computer (8 of 8 working): start it now with dure runs queue start queue-1, or raise the limit with dure runs queue limit",
    );
    for (const queueId of [undefined, "  "]) {
      expect(formatQueueWaitReason(reason, { queueId })).toBe(
        "waits for room on this computer (8 of 8 working): start it now with dure runs queue start <id>, or raise the limit with dure runs queue limit",
      );
    }
    expect(formatQueueWaitReason(reason, { queueId: "queue-2", host: "build-box", backendId: "ssh-1" })).toBe(
      "waits for room on build-box (8 of 8 working): start it now with dure runs queue start queue-2 --backend ssh-1, or raise the limit with dure runs queue limit --backend ssh-1",
    );
  });

  it("formats every queue wait reason in lowercase plain English using catalog labels", () => {
    expect(formatQueueWaitReason(null)).toBe("starting now");
    expect(formatQueueWaitReason({ kind: "computer_busy" })).toBe("waits for room on this computer");
    expect(formatQueueWaitReason({ kind: "usage_limit", providerId: "claude", accountName: "Work" }))
      .toBe("waits for Claude Code (Work)");
    expect(formatQueueWaitReason({ kind: "usage_limit", providerId: "codex", resetsAtMs: Date.UTC(2026, 0, 2, 15, 30) }))
      .toMatch(/^waits for Codex, free again at /);
    expect(formatQueueWaitReason({ kind: "account_removed", accountName: "Old" }))
      .toBe('account "Old" was removed');
    expect(formatQueueWaitReason({ kind: "permission_removed" }))
      .toBe("chosen permission is no longer allowed");
    expect(formatQueueWaitReason({ kind: "model_unavailable", model: "gpt-old" }))
      .toBe('model "gpt-old" is no longer available');
    expect(formatQueueWaitReason({ kind: "folder_unavailable", trustRequired: true }))
      .toBe("waits for folder trust");
    expect(formatQueueWaitReason({ kind: "start_blocked", code: "not_installed" }))
      .toBe("blocked (not_installed)");
    expect(formatQueueWaitReason({ kind: "start_blocked", code: "agent_start_queue_unreadable_row" }))
      .toBe("needs a newer Dure version");
  });
});

describe("dure runs queue", () => {
  function fixture({ capabilities = [AGENT_SPAWN_QUEUE_CAPABILITY], handler } = {}) {
    const requestBackend = vi.fn(handler ?? (async (_profile, envelope) => {
      switch (envelope.operation) {
        case "agent_spawn.queue.list":
          return {
            result: {
              schemaVersion: 1,
              items: [
                {
                  queueId: "queue-001",
                  position: 1,
                  providerId: "claude",
                  title: "Fix queue tests",
                  waitReason: { kind: "computer_busy", workingAgents: 4, maxWorking: 4 },
                },
              ],
              room: { workingAgents: 4, maxWorking: 4, configuredMaxWorking: null, autoMaxWorking: 4, loadLevel: "normal" },
            },
          };
        case "agent_spawn.queue.start_now":
          return {
            result: {
              schemaVersion: 1,
              queueId: envelope.body.queueId,
              started: { receipt: { plan: { agentId: "agent-started-1" } } },
            },
          };
        case "agent_spawn.queue.reorder":
          return {
            result: {
              schemaVersion: 1,
              queueId: envelope.body.queueId,
              position: envelope.body.move === "first" ? 1 : 2,
              items: [],
            },
          };
        case "agent_spawn.queue.remove":
          return {
            result: {
              schemaVersion: 1,
              queueId: envelope.body.queueId,
              removed: { queueId: envelope.body.queueId },
            },
          };
        case "agent_spawn.queue.limit.get":
          return {
            result: {
              schemaVersion: 1,
              room: { workingAgents: 2, maxWorking: 4, configuredMaxWorking: null, autoMaxWorking: 4, loadLevel: "normal" },
            },
          };
        case "agent_spawn.queue.limit.set":
          return {
            result: {
              schemaVersion: 1,
              room: {
                workingAgents: 2,
                maxWorking: envelope.body.maxWorking ?? 4,
                configuredMaxWorking: envelope.body.maxWorking,
                autoMaxWorking: 4,
                loadLevel: "normal",
              },
            },
          };
        default:
          throw new Error(`unexpected op ${envelope.operation}`);
      }
    }));
    const run = (args) => collectRunsCommand({
      opts: parseRunsOptions(args),
      requestBackend,
      resolveBackend: async () => queueBackend(capabilities),
    });
    return { requestBackend, run };
  }

  it("documents dure runs queue in RUNS_HELP", () => {
    expect(RUNS_HELP).toContain("dure runs queue [list] [--backend ID] [--json]");
    expect(RUNS_HELP).toContain("dure runs queue limit [auto | N] [--backend ID] [--json]");
  });

  it("lists, starts, reorders, removes and changes the working limit", async () => {
    const test = fixture();

    const listed = await test.run(["queue"]);
    expect(listed.ok).toBe(true);
    expect(runsCommandExitCode(listed)).toBe(0);
    expect(formatRunsCommand(listed)).toBe([
      "Room: 4/4 working (auto (4))",
      "POS\tID\tPROVIDER\tTITLE\tSTATUS",
      "#1\tqueue-001\tClaude Code\tFix queue tests\twaits for room on this computer (4 of 4 working): start it now with dure runs queue start queue-001, or raise the limit with dure runs queue limit",
    ].join("\n"));

    const started = await test.run(["queue", "start", "queue-001"]);
    expect(started.ok).toBe(true);
    expect(formatRunsCommand(started)).toBe("started queue-001 -> agent-started-1");

    const up = await test.run(["queue", "up", "queue-001"]);
    expect(up.ok).toBe(true);
    expect(test.requestBackend.mock.calls.at(-1)[1].body).toEqual({ schemaVersion: 1, queueId: "queue-001", move: "up" });
    expect(formatRunsCommand(up)).toBe("moved queue-001 to #2");

    const first = await test.run(["queue", "up", "queue-001", "--first"]);
    expect(first.ok).toBe(true);
    expect(test.requestBackend.mock.calls.at(-1)[1].body).toEqual({ schemaVersion: 1, queueId: "queue-001", move: "first" });
    expect(formatRunsCommand(first)).toBe("moved queue-001 to #1");

    const removed = await test.run(["queue", "remove", "queue-001"]);
    expect(removed.ok).toBe(true);
    expect(formatRunsCommand(removed)).toBe("removed queue-001");

    const limitGet = await test.run(["queue", "limit"]);
    expect(limitGet.ok).toBe(true);
    expect(formatRunsCommand(limitGet)).toBe("Room: 2/4 working (auto (4))");

    const limitSet = await test.run(["queue", "limit", "6"]);
    expect(limitSet.ok).toBe(true);
    expect(test.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_spawn.queue.limit.set",
      body: { schemaVersion: 1, maxWorking: 6 },
    });
    expect(formatRunsCommand(limitSet)).toBe("Room: 2/6 working (limit 6)");

    const limitAuto = await test.run(["queue", "limit", "auto"]);
    expect(limitAuto.ok).toBe(true);
    expect(test.requestBackend.mock.calls.at(-1)[1].body).toEqual({ schemaVersion: 1, maxWorking: null });
    expect(formatRunsCommand(limitAuto)).toBe("Room: 2/4 working (auto (4))");
  });

  it("keeps both commands on the selected backend in enqueue, list and error text", async () => {
    const listed = await fixture().run(["queue", "list", "--backend", "build-box", "--json"]);
    const json = JSON.stringify(listed);
    const [item] = listed.items;
    const reason = "waits for room on build-box (4 of 4 working): start it now with dure runs queue start queue-001 --backend build-box, or raise the limit with dure runs queue limit --backend build-box";
    expect(formatQueuedRun({ ok: true, item, backendProfileId: listed.backendProfileId })).toBe(`queued #1 (queue-001): ${reason}`);
    expect(formatRunsQueueCommand(listed).split("\n").at(-1)).toBe(`#1\tqueue-001\tClaude Code\tFix queue tests\t${reason}`);
    expect(JSON.stringify(listed)).toBe(json);

    const error = { code: "blocked", message: "Cannot start", waitReason: item.waitReason };
    const failed = { ok: false, backendProfileId: listed.backendProfileId };
    expect(formatRunsQueueCommand({ ...failed, queueId: item.queueId, error })).toBe(`blocked: Cannot start: ${reason}`);
    expect(formatRunsQueueCommand({ ...failed, error: { ...error, queueId: item.queueId } })).toBe(`blocked: Cannot start: ${reason}`);
  });

  it("refuses invalid queue subcommands, flags and limits", async () => {
    const test = fixture();
    expect(() => parseRunsOptions(["list", "--first"])).toThrow();
    expect(() => parseRunsOptions(["queue", "--confirm-restart"])).toThrow();
    expect((await test.run(["queue", "bogus"])).error.code).toBe("runs_request_invalid");
    expect((await test.run(["queue", "list", "--first"])).error.code).toBe("runs_request_invalid");
    expect((await test.run(["queue", "start"])).error.code).toBe("runs_request_invalid");
    expect((await test.run(["queue", "limit", "0"])).error.code).toBe("runs_request_invalid");
    expect((await test.run(["queue", "limit", "33"])).error.code).toBe("runs_request_invalid");
    expect((await test.run(["queue", "limit", "lots"])).error.code).toBe("runs_request_invalid");
    expect(test.requestBackend).not.toHaveBeenCalled();
  });

  it("surfaces blocked start_now wait reason cleanly through BackendTransportError", async () => {
    const profile = queueBackend().profile;
    const test = fixture({
      handler: async () => {
        const details = remoteRefusalDetails(profile, {
          code: "agent_start_queue_start_blocked",
          details: {
            disposition: "terminal",
            queueId: "queue-001",
            waitReason: { kind: "account_removed", providerId: "claude", accountName: "Work" },
          },
        });
        throw new BackendTransportError("backend_transport_remote_error", { details });
      },
    });
    const res = await test.run(["queue", "start", "queue-001"]);
    expect(res.ok).toBe(false);
    expect(runsCommandExitCode(res)).toBe(2);
    expect(res.error.code).toBe("agent_start_queue_start_blocked");
    expect(res.error.waitReason).toEqual({ kind: "account_removed", providerId: "claude", accountName: "Work" });
    expect(formatRunsCommand(res)).toContain('account "Work" was removed');
  });

  it("formats unreadable queue rows without printing null as the provider", async () => {
    const test = fixture({
      handler: async () => ({
        result: {
          schemaVersion: 1,
          items: [
            {
              queueId: "queue-future01",
              position: 1,
              providerId: null,
              title: "From newer version",
              waitReason: { kind: "start_blocked", code: "agent_start_queue_unreadable_row" },
              canStartNow: false,
              unreadable: true,
            },
          ],
          room: { workingAgents: 0, maxWorking: 4, configuredMaxWorking: null, autoMaxWorking: 4, loadLevel: "normal" },
        },
      }),
    });
    const listed = await test.run(["queue"]);
    expect(listed.ok).toBe(true);
    expect(formatRunsCommand(listed)).toBe([
      "Room: 0/4 working (auto (4))",
      "POS\tID\tPROVIDER\tTITLE\tSTATUS",
      "#1\tqueue-future01\t-\tFrom newer version\tneeds a newer Dure version",
    ].join("\n"));
  });
});

describe("automatic short-memory waiting (#4858 slice 4)", () => {
  it("parses --now, refuses --now with --when-room, and documents --now in RUN_HELP", () => {
    const opts = parseOpts(["--now", "--provider", "codex", "Urgent fix"], { run: true });
    expect(opts.now).toBe(true);
    expect(cloudRunProblem("codex", opts)).toBeUndefined();
    expect(cloudRunProblem("codex", { now: true, whenRoom: true })).toBe(
      "Pass --now or --when-room, not both.",
    );
    expect(spawnReuseProblem({ project: "p", name: "a", now: true }, {})).toMatch(/--now/);
    expect(RUN_HELP).toContain("--now");
  });

  it("formats single-line free-memory wait messages with name, queue ID, and up to 3 resting agents", () => {
    expect(formatMemoryWaitLine({ title: "Audit logs", queueId: "queue-abc123", position: 2 })).toBe(
      "Audit logs waits for free memory on this computer, #2 in line (queue-abc123). It starts by itself.",
    );
    expect(
      formatMemoryWaitLine({ title: "Audit logs", queueId: "queue-abc123", position: 2 }, { host: "build-box" }),
    ).toBe(
      "Audit logs waits for free memory on build-box, #2 in line (queue-abc123). It starts by itself.",
    );

    const withOne = formatMemoryWaitLine({
      title: "Audit logs",
      queueId: "queue-abc123",
      position: 1,
      restingAgents: [{ agentId: "agent-123", name: "reviewer" }],
    });
    expect(withOne).toBe(
      'Audit logs waits for free memory on this computer, #1 in line (queue-abc123). It starts by itself. Your agent reviewer (agent-123) is resting here. To give it the work instead: `dure send agent-123 "<task>"`, then `dure runs queue remove queue-abc123`.',
    );

    const withTwo = formatMemoryWaitLine({
      title: "Audit logs",
      queueId: "queue-abc123",
      position: 2,
      restingAgents: [
        { agentId: "agent-123", name: "reviewer" },
        { agentId: "agent-456", name: "tester" },
      ],
    });
    expect(withTwo).toBe(
      'Audit logs waits for free memory on this computer, #2 in line (queue-abc123). It starts by itself. Your agents reviewer (agent-123) and tester (agent-456) are resting here. To give one of them the work instead: `dure send agent-123 "<task>"`, then `dure runs queue remove queue-abc123`.',
    );

    const withFour = formatMemoryWaitLine({
      title: "Audit logs",
      queueId: "queue-abc123",
      position: 3,
      restingAgents: [
        { agentId: "agent-1", name: "alpha" },
        { agentId: "agent-2", name: "beta" },
        { agentId: "agent-3", name: "gamma" },
        { agentId: "agent-4", name: "delta" },
      ],
    });
    expect(withFour).not.toContain("\n");
    expect(withFour).toContain("Your agents alpha (agent-1), beta (agent-2) and gamma (agent-3) are resting here.");
    expect(withFour).not.toContain("delta");
    expect(withFour).toContain('To give one of them the work instead: `dure send agent-1 "<task>"`, then `dure runs queue remove queue-abc123`.');
  });

  it("skips automatic memory waiting for person starts, --now, --cloud, and older backends", async () => {
    const requestBackend = vi.fn();
    const caps = [AGENT_SPAWN_QUEUE_CAPABILITY, AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY];
    const base = {
      projectPath: "/repo",
      providerId: "claude",
      prompt: "Check logs",
      idempotencyKey: "run-1",
      backend: queueBackend(caps),
      requestBackend,
    };
    expect(await enqueueAgentRunWhenMemoryShort({ ...base, startedByAgent: false })).toEqual({ queued: false });
    expect(await enqueueAgentRunWhenMemoryShort({ ...base, startedByAgent: true, worktree: { kind: "cloud" } })).toEqual({ queued: false });
    expect(await enqueueAgentRunWhenMemoryShort({ ...base, startedByAgent: true, backend: queueBackend([AGENT_SPAWN_QUEUE_CAPABILITY]) })).toEqual({ queued: false });
    expect(await maybeQueueAgentRun({ now: true }, { runParent: { startedByAgent: true } })).toBe(false);
    expect(await maybeQueueAgentRun({}, { runParent: { startedByAgent: false } })).toBe(false);
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("leaves the worktree to the backend when an agent's chosen local start waits for memory", async () => {
    const backend = queueBackend([AGENT_SPAWN_QUEUE_CAPABILITY, AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY]);
    const requestBackend = vi.fn(async () => ({ result: { queued: true, item: { position: 1, queueId: "queued", title: "Fix" } } }));
    const opts = parseOpts(["--cloud-if-possible", "Fix"], { run: true });
    const placeChoice = { destination: { kind: "here", why: { reason: "room" } } };
    const { worktree } = runDestination(opts, { placeChoice });
    const report = await enqueueAgentRunWhenMemoryShort({
      backend, requestBackend, projectPath: "/repo", providerId: "codex", worktree,
      startedByAgent: true, prompt: "Fix", idempotencyKey: "queued-fix",
    });
    expect(report.queued).toBe(true);
    const { start } = requestBackend.mock.calls[0][1].body;
    expect(start.idempotencyKey).toBe("queued-fix");
    expect(start).not.toHaveProperty("worktree");
  });

  it("waits with the commit of the folder that keeps the task here", async () => {
    const backend = queueBackend([AGENT_SPAWN_QUEUE_CAPABILITY, AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY]);
    const requestBackend = vi.fn(async () => ({ result: { queued: true, item: { position: 1, queueId: "queued", title: "Fix" } } }));
    const why = { reason: "unpublished", files: 0, commits: 1, baseCommitSha: "b".repeat(40) };
    const args = { backend, requestBackend, projectPath: "/repo", providerId: "codex", why,
      startedByAgent: true, prompt: "Fix", idempotencyKey: "queued-base" };
    await enqueueAgentRunWhenMemoryShort(args);
    expect(requestBackend.mock.calls[0][1].body.start.baseCommitSha).toBe("b".repeat(40));
    await enqueueAgentRunWhenMemoryShort({ ...args, worktree: { kind: "project_root" } });
    expect(requestBackend.mock.calls[1][1].body.start).not.toHaveProperty("baseCommitSha");
  });

  it("says why a private task stays here when it must also wait for memory", async () => {
    const backend = queueBackend([AGENT_SPAWN_QUEUE_CAPABILITY, AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY]);
    const requestBackend = vi.fn(async () => ({ result: { queued: true, item: { position: 1, queueId: "queued", title: "Fix" } } }));
    const why = { reason: "cloud_task_private", kind: "home_path", line: 12 };
    const report = await enqueueAgentRunWhenMemoryShort({
      backend, requestBackend, projectPath: "/repo", providerId: "codex", why,
      startedByAgent: true, prompt: "Fix", idempotencyKey: "queued-here",
    });
    expect(report.message).toContain("It stays here: line 12 has a home folder path.");
    expect(report.placeNotice).toEqual({ kind: "here", why });
    expect(requestBackend.mock.calls[0][1].body.start).not.toHaveProperty("worktree");
  });

  it("queues the resolved workers only with support for moving their notices", async () => {
    const caps = [AGENT_SPAWN_QUEUE_CAPABILITY, AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY];
    const workers = ["agent-one", "agent-two"];
    const requestBackend = vi.fn(async () => ({ result: { queued: false } }));
    const args = {
      projectPath: "/repo", providerId: "codex", startedByAgent: true,
      handOffWorkers: workers, prompt: "Review", idempotencyKey: "split-review",
      requestBackend, environment: { DURE_AGENT_ID: "agent-lead" },
    };
    await enqueueAgentRunWhenMemoryShort({ ...args, backend: queueBackend(caps) });
    expect(requestBackend).not.toHaveBeenCalled();
    const supported = [...caps, "agent_manager.notices.v1"];
    await enqueueAgentRunWhenMemoryShort({ ...args, backend: queueBackend(supported) });
    expect(requestBackend.mock.calls[0][1]).toMatchObject({
      requiredCapabilities: supported,
      body: { handOffWorkers: workers, onlyWhenMemoryShort: true },
    });
  });

  it("enqueues agent starts when memory is short with distinct JSON state and no receipt", async () => {
    const caps = [AGENT_SPAWN_QUEUE_CAPABILITY, AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY];
    const requestBackend = vi.fn(async (_profile, envelope) => {
      expect(envelope.operation).toBe("agent_spawn.queue.enqueue");
      expect(envelope.requiredCapabilities).toEqual(caps);
      expect(envelope.body.onlyWhenMemoryShort).toBe(true);
      expect(envelope.body.callerClaim).toEqual({ agentId: "agent-lead" });
      expect(envelope.body.handOffReporters).toEqual(["agent-rep-1"]);
      expect(envelope.body).not.toHaveProperty("handOffWorkers");
      return {
        result: {
          schemaVersion: 1,
          queued: true,
          item: {
            queueId: "queue-mem001",
            idempotencyKey: "split-key-1",
            title: "Audit memory",
            position: 2,
            waitReason: { kind: "computer_busy", workingAgents: 4, maxWorking: 4, memoryCritical: true },
          },
          room: { workingAgents: 4, maxWorking: 4, configuredMaxWorking: null, autoMaxWorking: 4, loadLevel: "normal", memoryLevel: "critical" },
          restingAgents: [{ agentId: "agent-rest-1", name: "reviewer" }],
        },
      };
    });

    const report = await enqueueAgentRunWhenMemoryShort({
      projectPath: "/repo",
      providerId: "claude",
      permissionOverride: "require_approvals",
      startedByAgent: true,
      handOffReporters: ["agent-rep-1"],
      prompt: "Audit memory",
      idempotencyKey: "split-key-1",
      backend: queueBackend(caps),
      requestBackend,
      environment: { DURE_AGENT_ID: "agent-lead" },
    });
    expect(report.ok).toBe(true);
    expect(report.queued).toBe(true);
    expect(report.state).toBe("waiting_in_line");
    expect(report.reason).toBe("memory_short");
    expect(report.position).toBe(2);
    expect(report.queueId).toBe("queue-mem001");
    expect(report).not.toHaveProperty("receipt");
    expect(report.restingAgents).toEqual([{ agentId: "agent-rest-1", name: "reviewer" }]);
    expect(report.message).toBe(
      'Audit memory waits for free memory on this computer, #2 in line (queue-mem001). It starts by itself. Your agent reviewer (agent-rest-1) is resting here. To give it the work instead: `dure send agent-rest-1 "<task>"`, then `dure runs queue remove queue-mem001`.',
    );
  });

  it("lets the start go ahead when backend reports queued: false or measure is unreadable", async () => {
    const caps = [AGENT_SPAWN_QUEUE_CAPABILITY, AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY];
    const notShort = await enqueueAgentRunWhenMemoryShort({
      projectPath: "/repo",
      providerId: "claude",
      startedByAgent: true,
      prompt: "Start now",
      idempotencyKey: "run-go",
      backend: queueBackend(caps),
      requestBackend: vi.fn(async () => ({ result: { schemaVersion: 1, queued: false } })),
    });
    expect(notShort).toEqual({ queued: false });

    const unreadable = await enqueueAgentRunWhenMemoryShort({
      projectPath: "/repo",
      providerId: "claude",
      startedByAgent: true,
      prompt: "Start anyway",
      idempotencyKey: "run-unreadable",
      backend: queueBackend(caps),
      requestBackend: vi.fn(async () => {
        throw new Error("transport failed");
      }),
    });
    expect(unreadable).toEqual({ queued: false });
  });

  it("keeps a starter's batch window through a queued launch and requires its capability", async () => {
    const policy = "agent_runtime.inbox_wake_policy.v1";
    const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, item: { position: 1 } } }));
    const start = { projectPath: "/repo", providerId: "claude", interactionPreference: "native_cli",
      notifyBatchMs: 60000, prompt: "Review", idempotencyKey: "run-batch", requestBackend };
    const older = await enqueueAgentRun({ ...start, backend: queueBackend() });
    expect(older.error?.code).toBe("backend_capability_unsupported");
    expect(requestBackend).not.toHaveBeenCalled();
    await enqueueAgentRun({ ...start, backend: queueBackend([AGENT_SPAWN_QUEUE_CAPABILITY, policy]) });
    expect(requestBackend.mock.calls[0][1]).toMatchObject({ requiredCapabilities: [AGENT_SPAWN_QUEUE_CAPABILITY, policy],
      body: { start: { notifyBatchMs: 60000, interactionPreference: "native_cli" } } });
  });
});
