import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";

import {
  collectScheduleCommand,
  collectScheduleUpdate,
  formatScheduleCommand,
} from "../cli/lib/schedule-client.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

function installRemoteFixture() {
  const root = mkdtempSync(join(tmpdir(), "dure-schedules-"));
  roots.push(root);
  const bin = join(root, "bin");
  const requestLog = join(root, "requests.jsonl");
  mkdirSync(bin);
  const ssh = join(bin, "ssh");
  writeFileSync(
    ssh,
    `#!/usr/bin/env node
const { appendFileSync, readFileSync } = require("node:fs");
const request = JSON.parse(readFileSync(0, "utf8"));
appendFileSync(process.env.DURE_SCHEDULE_REQUEST_LOG, JSON.stringify(request) + "\\n");
const schedule = {
  schemaVersion: 1,
  scheduleId: request.body.scheduleId || "morning-triage",
  revision: request.operation === "schedule.delete" ? request.body.expectedRevision + 1 : 1,
  name: request.body.name || "Morning triage",
  enabled: request.body.enabled ?? true,
  expression: request.body.expression || "0 9 * * 1-5",
  timezone: request.body.timezone || "Asia/Seoul",
  runTemplate: request.body.runTemplate
    ? { ...request.body.runTemplate, projectId: request.body.runTemplate.projectId || "dure", projectPath: undefined }
    : { projectId: "dure", providerId: "codex", prompt: "triage ready work", permissionMode: "default" },
  createdAtMs: 1700000000000,
  updatedAtMs: 1700000000000,
};
if (request.operation === "schedule.delete") schedule.deletedAtMs = 1700000000000;
const occurrence = {
  schemaVersion: 2,
  scheduleId: request.body.scheduleId || "morning-triage",
  scheduleRevision: 1,
  trigger: request.operation === "schedule.run_once" ? { kind: "manual" } : { kind: "scheduled", scheduledForMs: 1700000040000 },
  idempotencyKey: request.body.idempotencyKey || "schedule-run-fixture",
  launchState: "started",
  operationId: "spawn-fixture",
  createdAtMs: 1700000040000,
  updatedAtMs: 1700000040001,
};
if (request.operation === "schedule.inspect") occurrence.run = {
  runId: "run-fixture", taskId: "task-fixture", dispatchId: "dispatch-fixture",
  generation: 1, workspaceId: "workspace-fixture", completed: true,
};
const result = request.operation === "schedule.list"
  ? { schemaVersion: 1, complete: true, schedules: [schedule] }
  : request.operation === "schedule.occurrences"
    ? { schemaVersion: 1, occurrences: [occurrence] }
    : request.operation === "schedule.run_once"
      ? { schemaVersion: 1, occurrence }
      : request.operation === "schedule.inspect"
        ? { schemaVersion: 1, occurrence, resultMarkdown: "Retained daily review report." }
        : { schemaVersion: 1, schedule };
process.stdout.write(JSON.stringify({
  schemaVersion: 1,
  apiVersion: "dure.backend-transport/v1",
  kind: "dure.backend.response",
  requestId: request.requestId,
  backend: {
    id: "remote-backend",
    generation: "remote-generation-1",
    protocol: { major: 1, minor: 0 },
    capabilities: ["schedule.delete", "schedule.list", "schedule.occurrences", "schedule.put", "schedule.show", "schedule.run_once", "schedule.inspect"],
    observedAtMs: Date.now(),
  },
  result,
}));
`,
  );
  chmodSync(ssh, 0o755);
  const knownHosts = join(root, "known-hosts");
  writeFileSync(knownHosts, "remote.example.test ssh-ed25519 fixture\n", {
    mode: 0o600,
  });
  writeFileSync(
    join(root, "backend-profiles.json"),
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [
        {
          id: "remote",
          default: true,
          transport: {
            kind: "ssh",
            host: "remote.example.test",
            port: 22,
            user: "dure",
            endpoint: { kind: "tcp", host: "127.0.0.1", port: 6767 },
            batchMode: true,
            strictHostKeyChecking: "yes",
            connectTimeoutMs: 1_000,
          },
          auth: { kind: "ssh_agent" },
          trust: {
            kind: "known_hosts",
            reference: "known-hosts-profile:remote",
          },
          expected: {
            backendId: "remote-backend",
            generation: "remote-generation-1",
            protocol: {
              minimum: { major: 1, minor: 0 },
              maximum: { major: 1, minor: 0 },
            },
            capabilities: [
              "schedule.delete",
              "schedule.list",
              "schedule.occurrences",
              "schedule.put",
              "schedule.show",
              "schedule.run_once",
              "schedule.inspect",
            ],
          },
          deadlineMs: 10_000,
        },
      ],
    }),
    { mode: 0o600 },
  );
  writeFileSync(
    join(root, "backend-ssh-references.json"),
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_ssh_references",
      references: [
        {
          reference: "known-hosts-profile:remote",
          kind: "known_hosts_file",
          path: knownHosts,
        },
      ],
    }),
    { mode: 0o600 },
  );
  return { bin, requestLog, root };
}

describe("dure schedule", () => {
  it.each([false, true])("negotiates optional runtime observation without changing older requests (%s)", async (capable) => {
    let request;
    const report = await collectScheduleCommand({
      action: "occurrences",
      backend: { profile: { id: "local", transport: { kind: "local" }, expected: {
        capabilities: capable ? ["schedule.runtime_observation_v1"] : [],
      } } },
      requestBackend: async (_profile, body) => {
        request = body;
        return { backend: { id: "local" }, result: { schemaVersion: 1, occurrences: [{
          schemaVersion: 2, scheduleId: "daily", scheduleRevision: 1, trigger: { kind: "manual" },
          idempotencyKey: "run", launchState: "started", operationId: "spawn", createdAtMs: 1, updatedAtMs: 1,
          ...(capable ? { runtime: { state: "unavailable", observedAtMs: 2, errorCode: "hmux_descriptor_unavailable" } } : {}),
        }] } };
      },
    });
    expect(report.kind).toBe("dure.schedules.occurrences");
    expect(request.body.includeRuntime).toBe(capable ? true : undefined);
    expect(request.requiredCapabilities.includes("schedule.runtime_observation_v1")).toBe(capable);
    expect(formatScheduleCommand(report)).toContain(capable ? "Runtime status unavailable" : "Started; awaiting report");
  });

  it("shows provider input and approval attention without claiming completion", () => {
    for (const [attention, text] of [["input_required", "Waiting for input"], ["approval_required", "Waiting for approval"]]) {
      const occurrence = { idempotencyKey: "run", launchState: "started", runtime: { state: "observed", lifecycle: "running", activity: "waiting", attention } };
      expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence })).toContain(text);
      expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence, run: { completed: true } } })).toContain("Report received");
    }
  });
  it("names a provider stopped at its sign-in as signed out", () => {
    const occurrence = { idempotencyKey: "run", launchState: "started",
      runtime: { state: "observed", lifecycle: "running", activity: "waiting", attention: "input_required", signedOut: true } };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence })).toContain("Signed out; waiting for a sign-in");
  });
  it("points a chat-runtime run at its Run record instead of a terminal session", () => {
    const occurrence = { idempotencyKey: "run", launchState: "started", operationId: "spawn-1",
      runtime: { state: "unavailable", observedAtMs: 2, errorCode: "schedule_runtime_not_native" } };
    const inspected = formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence });
    expect(inspected).toContain("Started on the chat runtime; inspect with dure runs show spawn-1; awaiting report");
    expect(inspected).not.toContain("Session:");
    expect(formatScheduleCommand({ kind: "dure.schedules.occurrences", occurrences: [{ ...occurrence, scheduleId: "daily",
      trigger: { kind: "manual" }, createdAtMs: 1 }] })).toContain("dure runs show spawn-1");
    // Any other unavailable observation keeps the generic status.
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence,
      runtime: { ...occurrence.runtime, errorCode: "schedule_runtime_not_stable" } } })).toContain("Runtime status unavailable");
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence, run: { completed: true } } }))
      .toContain("Report received");
  });

  it("names a chat-runtime run's conversation state and a sleeping or stopped run", () => {
    const occurrence = { idempotencyKey: "run", launchState: "started", operationId: "spawn-1",
      runtime: { state: "unavailable", observedAtMs: 2, errorCode: "schedule_runtime_not_native" } };
    for (const [conversation, text] of [
      [{ activity: "working", attention: "none" }, "Working on the chat runtime"],
      [{ activity: "waiting", attention: "none" }, "Idle on the chat runtime"],
      [{ activity: "waiting", attention: "input_required" }, "Waiting for input on the chat runtime"],
      [{ activity: "working", attention: "approval_required" }, "Waiting for approval on the chat runtime"],
      [{ activity: "waiting", attention: "error" }, "Turn failed on the chat runtime"],
      // An error beside the own login its queued prompt waits on (#2662);
      // a code this client doesn't know reads as before.
      [{ activity: "waiting", attention: "error", reasonCode: "codex_app_server_credential_stale" },
        "Signed out on the chat runtime"],
      [{ activity: "waiting", attention: "error", reasonCode: "claude_conversation_credential_stale" },
        "Signed out on the chat runtime"],
      [{ activity: "waiting", attention: "error", reasonCode: "provider_login_v9" }, "Turn failed on the chat runtime"],
    ]) {
      const status = formatScheduleCommand({ kind: "dure.schedules.inspect",
        occurrence: { ...occurrence, runtime: { ...occurrence.runtime, conversation } } });
      expect(status).toContain(text);
      expect(status).toContain("dure runs show spawn-1");
    }
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence,
      runtime: { ...occurrence.runtime, errorCode: "schedule_runtime_sleeping" } } }))
      .toContain("Asleep after idle; no report received");
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence,
      runtime: { ...occurrence.runtime, errorCode: "schedule_runtime_stopped" } } }))
      .toContain("Stopped; no report received");
  });

  it("says a run waits for the person's answer about its folder, or wasn't trusted", () => {
    const occurrence = { idempotencyKey: "run", launchState: "pending", operationId: "spawn-1" };
    const said = (patch) => formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence, ...patch } });
    expect(said({})).toBe("run — Queued");
    expect(said({ runtime: { state: "unavailable", observedAtMs: 2, errorCode: "agent_spawn_waiting_for_folder_trust" } }))
      .toBe("run — Waiting for the person to answer in Dure whether to trust its folder");
    expect(said({ runtime: { state: "unavailable", observedAtMs: 2, errorCode: "agent_spawn_waiting_for_folder_trust", folder: "/work/a\tb" } }))
      .toBe('run — Waiting for the person to answer in Dure whether to trust "/work/a\\tb"');
    expect(said({ launchState: "failed", errorCode: "schedule_skipped_folder_question" }))
      .toBe("run — Skipped: an earlier run was waiting for the person's answer about its folder");
    expect(said({ launchState: "failed", errorCode: "agent_spawn_folder_not_trusted" }))
      .toBe("run — Not started: the person didn't trust its folder in Dure");
  });

  it("names why a start failed and where to read the failed stage", () => {
    const failed = { idempotencyKey: "run", launchState: "failed", operationId: "spawn-1", errorCode: "hmux_managed_runtime_failed" };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: failed }))
      .toBe("run — Start failed: hmux_managed_runtime_failed; inspect with dure runs show spawn-1");
    // A refusal before preview has no Run record to point at.
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...failed, operationId: undefined,
      errorCode: "agent_spawn_provider_preflight_failed" } })).toBe("run — Start failed: agent_spawn_provider_preflight_failed");
    for (const errorCode of ["codex_app_server_credential_unavailable", "claude_conversation_credential_unavailable"]) {
      const status = formatScheduleCommand({ kind: "dure.schedules.occurrences", occurrences: [{ ...failed, errorCode,
        scheduleId: "daily", trigger: { kind: "manual" }, createdAtMs: 1 }] });
      expect(status).toContain("Start blocked: the provider is not signed in on the backend host");
      expect(status).toContain("dure accounts --help");
    }
  });

  it("requires exactly one project selector at the client boundary", async () => {
    const report = await collectScheduleCommand({
      action: "put",
      scheduleId: "morning-triage",
      expectedRevision: 0,
      idempotencyKey: "schedule-put-fixture",
      name: "Morning triage",
      enabled: true,
      expression: "0 9 * * 1-5",
      timezone: "Asia/Seoul",
      projectId: "dure",
      projectPath: "/srv/dure",
      providerId: "codex",
      prompt: "triage ready work",
      permissionMode: "default",
      backend: {
        profile: { id: "remote", transport: { kind: "ssh" } },
        transportOptions: {},
      },
      requestBackend: async () => {
        throw new Error("invalid input reached the backend");
      },
    });

    expect(report).toMatchObject({
      kind: "dure.schedules.error",
      error: { code: "backend_schedule_request_invalid" },
    });
  });

  it("rejects occurrence outcomes that violate the control-plane contract", async () => {
    const report = await collectScheduleCommand({
      action: "occurrences",
      scheduleId: "morning-triage",
      backend: {
        profile: { id: "remote", transport: { kind: "ssh" } },
        transportOptions: {},
      },
      requestBackend: async () => ({
        backend: { id: "remote-backend" },
        result: {
          schemaVersion: 1,
          occurrences: [
            {
              schemaVersion: 2,
              scheduleId: "morning-triage",
              scheduleRevision: 1,
              trigger: { kind: "scheduled", scheduledForMs: 1_700_000_040_000 },
              idempotencyKey: "schedule-run-fixture",
              launchState: "failed",
              operationId: "spawn-fixture",
              createdAtMs: 1_700_000_040_000,
              updatedAtMs: 1_700_000_040_001,
            },
          ],
        },
      }),
    });

    expect(report).toMatchObject({
      kind: "dure.schedules.error",
      error: { code: "backend_schedule_payload_invalid" },
    });
  });

  it("creates a backend-owned schedule without writing the legacy automation registry", () => {
    const fixture = installRemoteFixture();
    const result = spawnSync(
      process.execPath,
      [
        cliPath,
        "schedule",
        "create",
        "--id",
        "morning-triage",
        "--name",
        "Morning triage",
        "--project",
        "dure",
        "--provider",
        "codex",
        "--model",
        "gpt-6-astra",
        "--effort",
        "xhigh",
        "--cron",
        "0 9 * * 1-5",
        "--timezone",
        "Asia/Seoul",
        "--prompt",
        "triage ready work",
        "--backend",
        "remote",
        "--json",
      ],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          DURE_APP_CHANNEL: "stable",
          DURE_HOME: fixture.root,
          DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog,
          PATH: `${fixture.bin}:${process.env.PATH}`,
        },
      },
    );

    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      apiVersion: "dure.schedules/v1",
      kind: "dure.schedules.put",
      schedule: {
        scheduleId: "morning-triage",
        revision: 1,
        expression: "0 9 * * 1-5",
        timezone: "Asia/Seoul",
        runTemplate: { model: "gpt-6-astra", effort: "xhigh" },
      },
    });
    const request = JSON.parse(readFileSync(fixture.requestLog, "utf8"));
    expect(request).toMatchObject({
      operation: "schedule.put",
      expected: { requiredCapabilities: ["schedule.put"] },
      body: {
        schemaVersion: 1,
        scheduleId: "morning-triage",
        expectedRevision: 0,
        name: "Morning triage",
        enabled: true,
        expression: "0 9 * * 1-5",
        timezone: "Asia/Seoul",
        runTemplate: {
          projectId: "dure",
          providerId: "codex",
          prompt: "triage ready work",
          model: "gpt-6-astra",
          effort: "xhigh",
        },
      },
    });
    expect(existsSync(join(fixture.root, "automations.json"))).toBe(false);
    expect(existsSync(join(fixture.root, "automation-runs.json"))).toBe(false);
  });

  it("uses cwd when the project selector is omitted and accepts a prompt after --", () => {
    const fixture = installRemoteFixture();
    const result = spawnSync(
      process.execPath,
      [
        cliPath,
        "schedule",
        "create",
        "--id",
        "cwd-triage",
        "--cron",
        "*/5 * * * *",
        "--backend",
        "remote",
        "--json",
        "--",
        "triage from cwd",
      ],
      {
        cwd: fixture.root,
        encoding: "utf8",
        env: {
          ...process.env,
          DURE_APP_CHANNEL: "stable",
          DURE_HOME: fixture.root,
          DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog,
          PATH: `${fixture.bin}:${process.env.PATH}`,
        },
      },
    );

    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout).schedule.scheduleId).toBe("cwd-triage");
    const request = JSON.parse(readFileSync(fixture.requestLog, "utf8"));
    expect(request.body.runTemplate).toMatchObject({
      projectPath: realpathSync(fixture.root),
      providerId: "claude",
      prompt: "triage from cwd",
    });
    expect(request.body.runTemplate).not.toHaveProperty("permissionMode");
    expect(request.body).not.toHaveProperty("projectId");
    expect(request.body.runTemplate).not.toHaveProperty("model");
    expect(request.body.runTemplate).not.toHaveProperty("effort");
  });

  it.each([
    ["list", ["schedule", "list", "--backend", "remote", "--json"], "schedule.list"],
    ["show", ["schedule", "show", "morning-triage", "--backend", "remote", "--json"], "schedule.show"],
    [
      "delete",
      [
        "schedule",
        "delete",
        "morning-triage",
        "--expected-revision",
        "1",
        "--idempotency-key",
        "delete-fixture",
        "--backend",
        "remote",
        "--json",
      ],
      "schedule.delete",
    ],
    ["runs", ["schedule", "runs", "morning-triage", "--backend", "remote", "--json"], "schedule.occurrences"],
    ["run-once", ["schedule", "run-once", "morning-triage", "--expected-revision", "1", "--idempotency-key", "manual-review", "--backend", "remote", "--json"], "schedule.run_once"],
    ["inspect", ["schedule", "inspect", "schedule-run-fixture", "--backend", "remote", "--json"], "schedule.inspect"],
  ])("routes %s through the selected backend capability", (_label, argv, operation) => {
    const fixture = installRemoteFixture();
    const result = spawnSync(process.execPath, [cliPath, ...argv], {
      encoding: "utf8",
      env: {
        ...process.env,
        DURE_APP_CHANNEL: "stable",
        DURE_HOME: fixture.root,
        DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog,
        PATH: `${fixture.bin}:${process.env.PATH}`,
      },
    });

    expect(result.status).toBe(0);
    const request = JSON.parse(readFileSync(fixture.requestLog, "utf8"));
    expect(request.operation).toBe(operation);
    expect(request.expected.requiredCapabilities).toEqual([operation]);
  });

  it("displays launch acceptance separately from a retained completion report", () => {
    const occurrence = {
      idempotencyKey: "daily-review", launchState: "started", trigger: { kind: "manual" },
    };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence, resultMarkdown: null }))
      .toBe("daily-review — Started; awaiting report");
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: {
      ...occurrence, run: { completed: true },
    }, resultMarkdown: "Two findings." })).toBe("daily-review — Report received\n\nTwo findings.");
  });

  it("retires the file-backed auto command before loading the app registry", () => {
    const fixture = installRemoteFixture();
    const result = spawnSync(process.execPath, [cliPath, "auto", "list"], {
      encoding: "utf8",
      env: {
        ...process.env,
        DURE_APP_CHANNEL: "stable",
        DURE_HOME: fixture.root,
      },
    });

    expect(result.status).toBe(1);
    expect(result.stderr).toContain("retired");
    expect(result.stderr).toContain("dure schedule");
    expect(existsSync(join(fixture.root, "automations.json"))).toBe(false);
    expect(existsSync(join(fixture.root, "automation-runs.json"))).toBe(false);
  });
});

describe("dure schedule set", () => {
  const recorded = {
    schemaVersion: 1,
    scheduleId: "daily-review",
    revision: 4,
    name: "Daily review",
    enabled: true,
    expression: "0 9 * * 1-5",
    timezone: "Asia/Seoul",
    runTemplate: {
      projectId: "operations",
      providerId: "claude",
      prompt: "Review recent changes.",
      permissionMode: "skip_permissions",
      model: "claude-opus-5-5",
      effort: "high",
      executionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "g2" },
      worktree: { kind: "project_root" },
    },
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
  };

  function backendStub(requests) {
    return async (_profile, request) => {
      requests.push(request);
      const schedule = request.operation === "schedule.put"
        ? { ...recorded, revision: request.body.expectedRevision + 1, name: request.body.name,
          enabled: request.body.enabled, expression: request.body.expression, timezone: request.body.timezone,
          runTemplate: request.body.runTemplate }
        : recorded;
      return { backend: { id: "local" }, result: { schemaVersion: 1, schedule } };
    };
  }

  const local = { profile: { id: "local", transport: { kind: "local" } }, transportOptions: {} };

  it("pauses a schedule in place and keeps every other recorded field", async () => {
    const requests = [];
    const report = await collectScheduleUpdate({
      scheduleId: "daily-review", expectedRevision: 4, idempotencyKey: "pause-1",
      changes: { enabled: false }, backend: local, requestBackend: backendStub(requests),
    });

    expect(requests.map((request) => request.operation)).toEqual(["schedule.show", "schedule.put"]);
    expect(requests[1]).toMatchObject({
      requiredCapabilities: ["schedule.put", "schedule.worktree_project_root_v1"],
      body: {
        scheduleId: "daily-review", expectedRevision: 4, idempotencyKey: "pause-1",
        name: "Daily review", enabled: false, expression: "0 9 * * 1-5", timezone: "Asia/Seoul",
      },
    });
    expect(requests[1].body.runTemplate).toEqual(recorded.runTemplate);
    expect(report).toMatchObject({ kind: "dure.schedules.put", schedule: { revision: 5, enabled: false } });
    expect(formatScheduleCommand(report)).toContain("daily-review\t5\tdisabled");
  });

  it("keeps a schedule's recorded interface and asks for the capability that stores it", async () => {
    const requests = [];
    const terminal = { ...recorded, runTemplate: { ...recorded.runTemplate, interactionPreference: "native_cli" } };
    const stub = backendStub(requests);
    await collectScheduleUpdate({
      scheduleId: "daily-review", expectedRevision: 4, idempotencyKey: "pause-2",
      changes: { enabled: false }, backend: local,
      requestBackend: async (profile, request) => request.operation === "schedule.show"
        ? (requests.push(request), { backend: { id: "local" }, result: { schemaVersion: 1, schedule: terminal } })
        : stub(profile, request),
    });
    expect(requests[1].body.runTemplate).toEqual(terminal.runTemplate);
    expect(requests[1].requiredCapabilities).toContain("schedule.interaction_preference_v1");
  });

  it("puts against the caller's revision so the backend refuses a stale change", async () => {
    const requests = [];
    await collectScheduleUpdate({
      scheduleId: "daily-review", expectedRevision: 3, idempotencyKey: "edit-1",
      changes: { expression: "0 10 * * 1-5", prompt: "Review and summarize." },
      backend: local, requestBackend: backendStub(requests),
    });

    expect(requests[1].body).toMatchObject({
      expectedRevision: 3, enabled: true, expression: "0 10 * * 1-5",
      runTemplate: { prompt: "Review and summarize.", model: "claude-opus-5-5" },
    });
  });

  it("does not write when the current schedule cannot be read", async () => {
    const requests = [];
    const report = await collectScheduleUpdate({
      scheduleId: "daily-review", expectedRevision: 4, idempotencyKey: "pause-1",
      changes: { enabled: false }, backend: local,
      requestBackend: async (profile, request) => {
        requests.push(request);
        return { backend: { id: "local" }, result: { schemaVersion: 1 } };
      },
    });

    expect(report.kind).toBe("dure.schedules.error");
    expect(requests.map((request) => request.operation)).toEqual(["schedule.show"]);
  });

  it("routes set through show and a revision-checked put on the selected backend", () => {
    const fixture = installRemoteFixture();
    const result = spawnSync(process.execPath, [
      cliPath, "schedule", "set", "morning-triage", "--disabled", "--expected-revision", "1",
      "--idempotency-key", "pause-fixture", "--backend", "remote", "--json",
    ], {
      encoding: "utf8",
      env: { ...process.env, DURE_APP_CHANNEL: "stable", DURE_HOME: fixture.root, DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
    });

    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout).schedule).toMatchObject({ scheduleId: "morning-triage", enabled: false });
    const requests = readFileSync(fixture.requestLog, "utf8").trim().split("\n").map((line) => JSON.parse(line));
    expect(requests.map((request) => request.operation)).toEqual(["schedule.show", "schedule.put"]);
    expect(requests[1].body).toEqual({
      schemaVersion: 1, scheduleId: "morning-triage", expectedRevision: 1, idempotencyKey: "pause-fixture",
      name: "Morning triage", enabled: false, expression: "0 9 * * 1-5", timezone: "Asia/Seoul",
      runTemplate: { projectId: "dure", providerId: "codex", prompt: "triage ready work", permissionMode: "default" },
    });
  });

  it.each([
    ["no change", ["--expected-revision", "1"]],
    ["no revision", ["--disabled"]],
    ["both states", ["--enabled", "--disabled", "--expected-revision", "1"]],
    ["a fixed project", ["--disabled", "--project", "other", "--expected-revision", "1"]],
    ["a fixed provider", ["--disabled", "--provider", "codex", "--expected-revision", "1"]],
    ["a positional prompt", ["--expected-revision", "1", "--", "new prompt"]],
  ])("refuses %s before contacting the backend", (_label, extra) => {
    const fixture = installRemoteFixture();
    const result = spawnSync(process.execPath, [cliPath, "schedule", "set", "morning-triage", ...extra, "--backend", "remote"], {
      encoding: "utf8",
      env: { ...process.env, DURE_APP_CHANNEL: "stable", DURE_HOME: fixture.root, DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
    });

    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("dure schedule set <id>");
    expect(existsSync(fixture.requestLog)).toBe(false);
  });
});

describe("schedule workspace policy", () => {
  it("sends explicit project-root policy only to a capable backend", () => {
    const fixture = installRemoteFixture();
    const profilePath = join(fixture.root, "backend-profiles.json");
    const catalog = JSON.parse(readFileSync(profilePath, "utf8"));
    catalog.profiles[0].expected.capabilities.push("schedule.worktree_project_root_v1");
    writeFileSync(profilePath, JSON.stringify(catalog));
    const ssh = join(fixture.bin, "ssh");
    writeFileSync(ssh, readFileSync(ssh, "utf8").replace('capabilities: ["schedule.delete"', 'capabilities: ["schedule.worktree_project_root_v1", "schedule.delete"'));
    const result = spawnSync(process.execPath, [cliPath, "schedule", "create", "--id", "operations", "--project", "dure", "--cron", "0 9 * * *", "--no-worktree", "--backend", "remote", "--json", "--", "Review operations"], {
      encoding: "utf8", env: { ...process.env, DURE_HOME: fixture.root, DURE_APP_CHANNEL: "stable", DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
    });
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout).schedule.runTemplate.worktree).toEqual({ kind: "project_root" });
    expect(JSON.parse(readFileSync(fixture.requestLog, "utf8"))).toMatchObject({
      expected: { requiredCapabilities: ["schedule.put", "schedule.worktree_project_root_v1"] },
      body: { runTemplate: { worktree: { kind: "project_root" } } },
    });
  });

  it.each([["--base-commit", "a".repeat(40)], ["--branch", "task"], ["--setup-command", "echo setup"]])("rejects Git options with --no-worktree: %j", (...extra) => {
    const fixture = installRemoteFixture();
    const result = spawnSync(process.execPath, [cliPath, "schedule", "create", "--project", "dure", "--cron", "0 9 * * *", "--no-worktree", ...extra, "--backend", "remote", "--", "Review operations"], {
      encoding: "utf8", env: { ...process.env, DURE_HOME: fixture.root, DURE_APP_CHANNEL: "stable", DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
    });
    expect(result.status).not.toBe(0);
    expect(existsSync(fixture.requestLog)).toBe(false);
  });

  it("does not silently ignore --no-worktree on an older backend", () => {
    const fixture = installRemoteFixture();
    const result = spawnSync(process.execPath, [cliPath, "schedule", "create", "--id", "operations", "--project", "dure", "--cron", "0 9 * * *", "--no-worktree", "--backend", "remote", "--json", "--", "Review operations"], {
      encoding: "utf8", env: { ...process.env, DURE_HOME: fixture.root, DURE_APP_CHANNEL: "stable", DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
    });
    expect(result.status).not.toBe(0);
    expect(existsSync(fixture.requestLog)).toBe(false);
  });
});


describe("schedule argv prompt option placement", () => {
  it.each(["create", "put"])("checks %s options before recording a schedule", (action) => {
    const fixture = installRemoteFixture();
    const run = (args) => spawnSync(process.execPath, [cliPath, "schedule", action, ...args], {
      encoding: "utf8", env: { ...process.env, HOME: fixture.root, DURE_HOME: fixture.root,
        HMUX_DISCOVERY_ROOT: join(fixture.root, "hmux"), DURE_APP_CHANNEL: "stable",
        DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
    });
    for (const message of [["--", "hello"], ["hello", "--"]]) {
      const result = run([...message, "--json"]);
      expect(result.status).toBe(2);
      expect(result.stderr).toBe("--json came after the message; put options before the message or before --\n");
      expect(existsSync(fixture.requestLog)).toBe(false);
    }
    for (const flag of ["--help", "-h"]) {
      const result = run(["hello", flag]);
      expect(result.status).toBe(2);
      expect(result.stderr).toBe(`${flag} came after the message; put options before the message or before --\n`);
      expect(existsSync(fixture.requestLog)).toBe(false);
    }
    for (const [args, text] of [
      [["use --json here"], "use --json here"],
      [["hello", "--name", "after-text", "--json"], "hello"],
      [["--", "-dash", "--unknown"], "-dash --unknown"],
    ]) {
      const result = run(["--project", "dure", "--cron", "0 9 * * *", "--backend", "remote", "--json", ...args]);
      expect(result.status, result.stderr).toBe(0);
      expect(JSON.parse(result.stdout).schedule.runTemplate.prompt).toBe(text);
      rmSync(fixture.requestLog);
    }
  });
});
