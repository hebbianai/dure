// Run the CLI against a disposable, scripted backend. Only the fixture
// handles the task, and it never creates a worker.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { WORK_LEVEL, QUEUED_WORK_LEVEL } from "../cli/lib/contracts/work-level-launch.mjs";
import { PROVIDER_CHECKING, PROVIDER_CHOICE } from "../cli/lib/contracts/launch-provider.mjs";
import { receipt, succeededStructuredReceipt, worktree } from "./fixtures/agent-spawn-receipts.mjs";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));

it.runIf(process.platform !== "win32")("applies once after a cold check and queues Auto without a preview", async () => {
  const home = await mkdtemp(join(tmpdir(), "dure-choice-"));
  const queue = "agent_spawn.queue.v1";
  const { profile, socketPath } = managedLocalCatalog(home, ["agent_spawn.start.v1", PROVIDER_CHOICE, queue, WORK_LEVEL, QUEUED_WORK_LEVEL],
    { backendId: "fixture" });
  let cold = true;
  let full = false;
  const { requests, server } = localBackendServer(profile, ({ operation, body }) => {
    if (operation === "agent_spawn.queue.enqueue") {
      return { schemaVersion: 1, item: { queueId: "queued", position: 1 } };
    }
    if (operation !== "agent_spawn.start" || cold) {
      cold = false;
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: PROVIDER_CHECKING, disposition: "retry_same" },
      });
    }
    if (full) {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "agent_spawn_no_provider_room", disposition: "terminal", details: {
          logins: [{ providerId: "codex", executionProfile: { kind: "provider_default" },
            reason: "limit", limit: { window: "weekly", resetsAtMs: null } }],
          other: "private detail",
        } },
      });
    }
    const { note, place, name, prepareOnly, workLevel, ...settings } = body;
    settings.worktree ??= worktree();
    if (workLevel) {
      settings.model = "chosen-model";
      settings.effort ??= "high";
    }
    const applied = succeededStructuredReceipt({
      ...settings, agentName: name, agentNameSupplied: true, providerId: "codex",
      executionProfile: { kind: "provider_default" }, projectId: place.projectId,
      promptDigest: "sha256:" + createHash("sha256").update(note).digest("hex"),
    });
    const preview = receipt(applied.plan.request);
    preview.plan = applied.plan;
    return { schemaVersion: 1, receipt: prepareOnly ? preview : applied,
      place: { kind: "project", projectId: place.projectId, path: home },
      conversation: prepareOnly ? null : { conversation: "personal-start", seq: 1 },
      ...(prepareOnly ? { providerNotice: { reason: "only_login",
        ...(workLevel ? { workLevel: { kind: workLevel.kind, levelRevision: 8,
          effort: settings.effort, reason: body.effort ? "override" : "low" } } : {}) } } : {}) };
  });
  try {
    await listen(server, socketPath);
    const run = (...options) => promisify(execFile)(process.execPath, [cli, "run", "--deadline-ms", "15000",
      ...(options.includes("--kind") ? [] : ["--provider", "auto"]), "--project", "dure", "--name", "worker", "--no-parent", "--json",
      ...options, "Read the draft"], {
      env: { PATH: process.env.PATH, HOME: home, DURE_HOME: home, DURE_APP_CHANNEL: "stable",
        HMUX_DISCOVERY_ROOT: join(home, "discovery") },
    });
    const { stdout } = await run("--cloud-if-possible");
    expect(JSON.parse(stdout).hostWarnings[0].message).toContain("It works in its own worktree, branch agent/codex-1.");
    for (const { body } of requests) expect(body).not.toHaveProperty("worktree");
    expect(requests.map(({ body }) => [body.providerId, body.prepareOnly])).toEqual([
      ["auto", true], ["auto", true], ["codex", false],
    ]);
    expect(requests[0].body).toEqual(requests[1].body);
    expect(requests[2].body.idempotencyKey).toBe(requests[0].body.idempotencyKey);
    await run("--when-room");
    expect(requests).toHaveLength(4);
    expect(requests[3]).toMatchObject({ operation: "agent_spawn.queue.enqueue",
      expected: { requiredCapabilities: expect.arrayContaining([PROVIDER_CHOICE, queue]) },
      body: { start: { providerId: "auto", permissionOverride: "require_approvals" } } });
    expect(requests[3].body.start).not.toHaveProperty("executionProfile");

    full = true;
    const refused = await run().then(() => undefined, (error) => error.stdout);
    expect(refused).toContain("codex (default account) — full");
    expect(refused).not.toContain("private detail");
    expect(requests).toHaveLength(5);
    expect(requests[4].body.prepareOnly).toBe(true);
    full = false;
    for (const args of [["--account", "default"], ["--provider", "auto", "--account", "work"], ["--cloud"]]) {
      await expect(run("--kind", "medium", ...args)).rejects.toThrow();
    }
    expect(requests).toHaveLength(5);
    await run("--kind", "medium", "--provider", "codex", "--account", "default", "--effort", "high");
    expect(requests).toHaveLength(7);
    const pinned = { kind: "medium", providerId: "codex", executionProfile: { kind: "provider_default" } };
    expect(requests[5]).toMatchObject({ operation: "agent_spawn.start",
      expected: { requiredCapabilities: expect.arrayContaining([PROVIDER_CHOICE, WORK_LEVEL]) },
      body: { providerId: "auto", workLevel: pinned, effort: "high", prepareOnly: true } });
    expect(requests[5].body).not.toHaveProperty("executionProfile");
    expect(requests[6].body).toMatchObject({ providerId: "codex", model: "chosen-model", effort: "high",
      executionProfile: pinned.executionProfile, prepareOnly: false, idempotencyKey: requests[5].body.idempotencyKey });
    expect(requests[6].body).not.toHaveProperty("workLevel");
    await run("--kind", "hard", "--when-room");
    expect(requests).toHaveLength(8);
    expect(requests[7]).toMatchObject({ operation: "agent_spawn.queue.enqueue",
      expected: { requiredCapabilities: expect.arrayContaining([queue, PROVIDER_CHOICE, WORK_LEVEL, QUEUED_WORK_LEVEL]) },
      body: { start: { providerId: "auto", workLevel: { kind: "hard" } } } });
  } finally {
    await new Promise((resolve) => server.close(resolve));
    await rm(home, { recursive: true, force: true });
  }
}, 30_000);
