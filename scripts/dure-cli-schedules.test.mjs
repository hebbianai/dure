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
  MAX_SCHEDULE_OCCURRENCES,
} from "../cli/lib/schedule-client.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

const SCHEDULE_CAPABILITIES = ["schedule.delete", "schedule.list", "schedule.occurrences", "schedule.put",
  "schedule.show", "schedule.run_once", "schedule.inspect"];

/** A remote backend that answers schedule requests. `capabilities` are the
 * ones it has besides, and `runs` the Run records it lists by selector. */
function installRemoteFixture({ capabilities: more = [], runs = [] } = {}) {
  const capabilities = [...SCHEDULE_CAPABILITIES, ...more];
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
  ...(request.body.agentPrompt ? { agentPrompt: request.body.agentPrompt } : { runTemplate: request.body.runTemplate
    ? { ...request.body.runTemplate, projectId: request.body.runTemplate.projectId || "dure", projectPath: undefined }
    : { projectId: "dure", providerId: "codex", prompt: "triage ready work", permissionMode: "default" } }),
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
if (request.expected.requiredCapabilities.includes("schedule.cleanup_v1")) {
  occurrence.cleanup = { agentId: "agent-fixture", name: "Review", revision: "a".repeat(64) };
  occurrence.runtime = { state: "unavailable", errorCode: "schedule_runtime_not_native", observedAtMs: 2,
    conversation: { activity: "waiting", attention: "error" } };
}
const progress = request.expected.requiredCapabilities.includes("schedule.progress_v1");
if (progress) {
  schedule.enabled = false;
  schedule.autoPause = { reason: "sign_in", atMs: 1700000640000 };
  occurrence.blockedReason = "sign_in";
}
if (!progress && request.operation === "schedule.inspect") occurrence.run = {
  runId: "run-fixture", taskId: "task-fixture", dispatchId: "dispatch-fixture",
  generation: 1, workspaceId: "workspace-fixture", completed: true,
};
const runs = ${JSON.stringify(runs)};
const result = request.operation === "agent_spawn.list"
  ? { schemaVersion: 1, nextCursor: null,
    runs: runs.filter((run) => [run.name, run.agentId, run.operationId].includes(request.body.selector)) }
  : request.operation === "agent_runtime.projection.inspect"
  ? { schemaVersion: 1, state: "unmanaged", agentId: request.body.agentId }
  : request.operation === "schedule.list"
  ? { schemaVersion: 1, complete: true, schedules: [schedule] }
  : request.operation === "schedule.occurrences"
    ? { schemaVersion: 1, occurrences: [occurrence] }
    : request.operation === "schedule.run_once"
      ? { schemaVersion: 1, occurrence }
      : request.operation === "schedule.inspect"
        ? { schemaVersion: 1, occurrence, resultMarkdown: progress ? null : "Retained daily review report." }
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
    capabilities: ${JSON.stringify(capabilities)},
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
            capabilities,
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
  it("lists the exact resume command for each removal pause", () => {
    const report = {
      kind: "dure.schedules.list", source: { profileId: "vm" },
      schedules: ["daily", "weekly"].map((scheduleId) => ({
        scheduleId, revision: 7, enabled: false, pausedByRemoval: true, runTemplate: { projectId: "shop" },
      })),
    };
    for (const id of ["daily", "weekly"])
      expect(formatScheduleCommand(report)).toContain("dure schedule set " + id + " --expected-revision 7 --enabled --backend vm");
  });

  it("points to terminal approvals when scheduling a new agent", () => {
    const schedule = { scheduleId: "weekly", enabled: true, runTemplate: { providerId: "oh-my-pi", projectId: "repo" } };
    const session = { sessionId: "running", workspaceId: "here", providerId: "oh-my-pi" };
    const occurrence = { idempotencyKey: "run", launchState: "started", runtime: { session } };
    expect(formatScheduleCommand({ kind: "dure.schedules.run_once", occurrence }))
      .toContain("Oh My Pi shows its questions only in its terminal.");
    expect(formatScheduleCommand({ kind: "dure.schedules.put", schedule }))
      .toContain("Oh My Pi shows its questions only in its terminal.");
    schedule.runTemplate.permissionMode = "skip_permissions";
    occurrence.runtime.permissionMode = "skip_permissions";
    expect(formatScheduleCommand({ kind: "dure.schedules.put", schedule })).not.toContain("only in its terminal");
    expect(formatScheduleCommand({ kind: "dure.schedules.run_once", occurrence })).not.toContain("only in its terminal");
  });
  it("advertises the opt-in progress fields to a current schedule reader", () => {
    const manifest = JSON.parse(readFileSync(new URL("../cli/lib/control-plane-build-identity.json", import.meta.url), "utf8"));
    expect(manifest.identity.capabilities).toContain("schedule.progress_v1");
    expect(manifest.identity.capabilities).toContain("schedule.removal_pause_v1");
  });

  it.each([
    ["no_turn", "no turn started within 10 minutes"],
    ["sign_in", "sign-in required"],
    ["usage_limit", "provider usage limit reached"],
    ["question", "provider waiting for an answer or approval"],
    ["folder_trust", "folder trust required"],
    ["start_failed", "agent failed to start"],
  ])("explains %s on the occurrence line", (blockedReason, words) => {
    const occurrence = { idempotencyKey: "run", launchState: "started", blockedReason };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence })).toBe(`run — Blocked: ${words}`);
  });

  it.each([
    ["start_failed", "hmux_managed_runtime_failed", "Start failed: hmux_managed_runtime_failed; inspect with dure runs show spawn-1"],
    ["sign_in", "codex_app_server_credential_unavailable", "the provider is not signed in on the backend host; sign in there with the provider's CLI (see dure accounts --help), then run again"],
    ["folder_trust", "agent_spawn_folder_not_trusted", "Not started: the person didn't trust its folder in Dure"],
    ["folder_trust", "schedule_skipped_folder_question", "Skipped: an earlier run was waiting for the person's answer about its folder"],
  ])("keeps the recovery advice for %s (%s)", (blockedReason, errorCode, words) => {
    const occurrence = { idempotencyKey: "run", launchState: "failed", operationId: "spawn-1", blockedReason, errorCode };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence })).toBe(`run — Blocked: ${words}`);
  });

  it.each([
    ["no_turn", "none", "no turn started within 10 minutes"],
    ["usage_limit", "error", "provider usage limit reached"],
  ])("keeps the Chat inspection command for %s", (blockedReason, attention, words) => {
    const occurrence = { idempotencyKey: "run", launchState: "started", operationId: "spawn-1", blockedReason,
      runtime: { state: "unavailable", errorCode: "schedule_runtime_not_native", conversation: { activity: "waiting", attention } } };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence }))
      .toBe(`run — Blocked: ${words}; inspect with dure runs show spawn-1`);
  });

  it.each(["unknown", "a_later_reason", "constructor"])("still lists schedules and runs for the reason %s", async (reason) => {
    const ask = (action) => collectScheduleCommand({
      action,
      backend: { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: ["schedule.progress_v1"] } } },
      requestBackend: async () => ({ backend: { id: "local" }, result: action === "list"
        ? { schemaVersion: 1, complete: true, schedules: [{ schemaVersion: 1, scheduleId: "daily", revision: 2, name: "Daily",
          enabled: false, expression: "0 9 * * *", timezone: "UTC", createdAtMs: 1, updatedAtMs: 2, autoPause: { reason, atMs: 2 },
          runTemplate: { projectId: "dure", providerId: "codex", prompt: "Review", permissionMode: "default" } }] }
        : { schemaVersion: 1, occurrences: [{ schemaVersion: 2, scheduleId: "daily", scheduleRevision: 1, trigger: { kind: "manual" },
          idempotencyKey: "run", launchState: "started", operationId: "spawn", createdAtMs: 1, updatedAtMs: 1, blockedReason: reason }] } }),
    });
    expect(formatScheduleCommand(await ask("list"))).toContain("made no progress (reason unknown to this version of Dure). Off since");
    expect(formatScheduleCommand(await ask("occurrences"))).toContain("Blocked: reason unknown to this version of Dure");
  });

  it("names the usage limit behind a terminal input dialog", () => {
    const occurrence = { idempotencyKey: "run", launchState: "started", blockedReason: "usage_limit",
      runtime: { state: "observed", attention: "input_required" } };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence }))
      .toBe("run — Blocked: provider usage limit reached. Waiting for input; awaiting report");
  });

  it("keeps the question on a blocked run", () => {
    const occurrence = { idempotencyKey: "run", launchState: "started", blockedReason: "question",
      runtime: { state: "observed", attention: "approval_required" } };
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence }))
      .toBe("run — Blocked: Waiting for approval; awaiting report");
  });

  it("names what is wrong with a command's words, then its usage", () => {
    // Refused before a backend is asked: nothing reaches the fixture's request log.
    const fixture = installRemoteFixture();
    const refused = (...args) => spawnSync(process.execPath, [cliPath, "schedule", ...args], {
      encoding: "utf8", env: { ...process.env, HOME: fixture.root, DURE_HOME: fixture.root,
        HMUX_DISCOVERY_ROOT: join(fixture.root, "hmux"), DURE_APP_CHANNEL: "stable",
        DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
    });
    for (const [args, problem, usage, status = 1] of [
      [["create", "do it"], '--cron "M H D M W" is needed: it says when the schedule runs.', "dure schedule create"],
      [["create", "--cron", "0 9 * * *", "--no-worktree", "--base-commit", "abc123", "do it"],
        "--no-worktree runs in the project's folder, so it takes no --base-commit.", "dure schedule create"],
      [["create", "--agent", "worker", "--provider", "codex", "--cron", "0 9 * * *", "do it"],
        "--agent sends the prompt to an agent that exists, so it takes no --provider: that describes a new one.", "dure schedule create"],
      // An option without its value takes the next word: named, not read as a missing --cron.
      [["create", "--agent", "--cron", "0 9 * * *", "do it"], "--agent needs a value: --cron came right after it.", "dure schedule create"],
      [["delete", "nightly", "--backend", "remote"],
        "--expected-revision N is needed, a whole number from 1: dure schedule show nightly --backend remote prints the revision.",
        "dure schedule delete"],
      [["delete", "nightly", "--expected-revision", "abc"],
        "--expected-revision N is needed, a whole number from 1: dure schedule show nightly prints the revision.", "dure schedule delete"],
      [["set", "nightly", "--expected-revision", "2"],
        "Say what to change: --enabled, --disabled, --cron, --timezone, --name, --prompt, --model or --effort.", "dure schedule set"],
      [["set", "nightly", "--expected-revision", "2", "new prompt"],
        "dure schedule set takes one schedule ID; give a new prompt with --prompt TEXT.", "dure schedule set"],
      // An option of create is refused where a mistyped one is, with what it would have meant.
      [["set", "nightly", "--expected-revision", "2", "--provider", "codex", "--enabled"],
        "set doesn't change --provider: a schedule keeps its ID, and the agent it starts or sends to. Create another schedule for that.",
        "dure schedule set", 2],
      // One of set's own options written with "=" is a typing mistake, not an option of create.
      [["set", "nightly", "--expected-revision", "2", "--name=Fix"], "Unknown flag --name=Fix. Did you mean --name?", "dure schedule set", 2],
      [["set", "nightly", "--cron", "--expected-revision", "2"], "--cron needs a value: --expected-revision came right after it.", "dure schedule set"],
      [["create", "--backend", "--cron", "0 9 * * *", "do it"], "--backend needs a value: --cron came right after it.", "dure schedule create"],
      [["prune", "--backend", "remote"], "dure schedule prune needs one schedule ID; dure schedule list --backend remote shows them.", "dure schedule prune"],
    ]) {
      const result = refused(...args);
      expect(result.status, args.join(" ")).toBe(status);
      expect(result.stdout).toBe("");
      expect(result.stderr.startsWith(`${problem}\nUsage: ${usage}`), result.stderr).toBe(true);
    }
    expect(existsSync(fixture.requestLog)).toBe(false);
  });

  it.each(["help", "README.md"])("explains automatic pauses in %s", (source) => {
    const text = (source === "help"
      ? spawnSync(process.execPath, [cliPath, "schedule", "--help"], { encoding: "utf8" }).stdout
      : readFileSync(new URL(`../cli/${source}`, import.meta.url), "utf8")).replace(/\s+/gu, " ");
    expect(text).toContain("three timed runs in a row");
    expect(text).toContain("10 minutes");
    expect(text).toContain("before its first turn");
    expect(text).toContain("even after a turn");
    expect(text).toContain("doesn't report turns to Dure");
    expect(text).toContain("counts only if it fails to start or waits for folder trust");
    expect(text).toContain("the waiting run starts");
    expect(text).toContain("the schedule stays off");
    expect(text).toContain("dure schedule set ID --enabled --expected-revision N");
  });

  it.each([
    ["list", [], "schedules"],
    ["show", ["morning-triage"], "schedule"],
    ["runs", ["morning-triage"], "occurrences"],
    ["inspect", ["schedule-run-fixture"], "occurrence"],
  ])("explains a blocked schedule in %s and its JSON", (command, args, key) => {
    const fixture = installRemoteFixture({ capabilities: ["schedule.progress_v1"] });
    const read = (...flags) => {
      const result = spawnSync(process.execPath, [cliPath, "schedule", command, ...args, "--backend", "remote", ...flags], {
        encoding: "utf8",
        env: { ...process.env, DURE_APP_CHANNEL: "stable", DURE_HOME: fixture.root,
          DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
      });
      expect(result.status, result.stderr).toBe(0);
      return result.stdout.trim();
    };
    const text = read();
    const report = JSON.parse(read("--json"))[key];
    const item = Array.isArray(report) ? report[0] : report;
    if (key.startsWith("schedule")) {
      expect(text.split("\n")).toContain("morning-triage paused itself after 3 runs made no progress (sign-in required). Off since 2023-11-14T22:24:00.000Z. Resume with dure schedule set morning-triage --expected-revision 1 --enabled --backend remote");
      expect(item).toMatchObject({ enabled: false, autoPause: { reason: "sign_in", atMs: 1700000640000 } });
    } else {
      expect(text).toContain("Blocked: sign-in required");
      expect(item).toMatchObject({ launchState: "started", blockedReason: "sign_in" });
    }
  });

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
    // Any other unavailable observation keeps the generic status: a failed
    // start, on the agent's login or not, is named only for a prompt that waits.
    for (const other of [{ errorCode: "schedule_runtime_not_stable" }, { errorCode: "schedule_runtime_repair_required" },
      { errorCode: "schedule_runtime_repair_required", signedOut: true }]) {
      expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence,
        runtime: { ...occurrence.runtime, ...other } } })).toContain("Runtime status unavailable");
    }
    expect(formatScheduleCommand({ kind: "dure.schedules.inspect", occurrence: { ...occurrence, run: { completed: true } } }))
      .toContain("Report received");
  });

  it("says that a schedule list is not complete", () => {
    const list = { kind: "dure.schedules.list", schedules: [], complete: false };
    expect(formatScheduleCommand(list)).toBe("Not all schedules are shown.");
    expect(formatScheduleCommand({ ...list, complete: true })).toBe("No Dure schedules.");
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

  it.each([[MAX_SCHEDULE_OCCURRENCES - 1, true], [MAX_SCHEDULE_OCCURRENCES, false]])(
    "reports whether occurrence history is complete with %i results", async (length, complete) => {
      const occurrences = Array.from({ length }, (_, index) => ({
        schemaVersion: 2, scheduleId: "daily", scheduleRevision: 1, trigger: { kind: "manual" },
        idempotencyKey: `run-${index}`, launchState: "started", operationId: `spawn-${index}`,
        createdAtMs: 1000 - index, updatedAtMs: 1000 - index,
      }));
      const report = await collectScheduleCommand({
        action: "occurrences", scheduleId: "daily",
        backend: { profile: { id: "remote", transport: { kind: "ssh" } }, transportOptions: {} },
        requestBackend: async () => ({ backend: { id: "remote-backend" }, result: { schemaVersion: 1, occurrences } }),
      });
      expect(report.occurrences).toHaveLength(length);
      expect(report.complete).toBe(complete);
      expect(formatScheduleCommand(report).includes("Read the newest 256 occurrences only")).toBe(!complete);
    },
  );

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
    ["a fixed agent", ["--disabled", "--agent", "other", "--expected-revision", "1"]],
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

describe("a schedule that sends its prompt to an agent that exists", () => {
  const AGENT_TARGETS = "schedule.agent_target_v1";
  const worker = { agentId: "agent-work-3", operationId: "spawn-work-3", name: "work-3", providerId: "claude",
    workspaceId: "workspace-remote", projectId: "project-remote", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 2 };
  const sends = { schemaVersion: 1, scheduleId: "check-in", revision: 2, name: "Check-in", enabled: true,
    expression: "0 * * * *", timezone: "UTC", agentPrompt: { agentId: worker.agentId, prompt: "How is it going?" },
    createdAtMs: 1_700_000_000_000, updatedAtMs: 1_700_000_000_000 };
  const starts = { ...sends, scheduleId: "daily-review", agentPrompt: undefined,
    runTemplate: { projectId: "operations", providerId: "claude", prompt: "Review recent changes." } };
  delete starts.agentPrompt;
  const backendWith = (...capabilities) =>
    ({ profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } }, transportOptions: {} });
  const create = { action: "put", scheduleId: "check-in", expectedRevision: 0, idempotencyKey: "check-in-create",
    name: "Check-in", enabled: true, expression: "0 * * * *", timezone: "UTC",
    agentId: worker.agentId, prompt: "How is it going?" };
  /** Answers every request with `result(request)` and records it. */
  const answering = (requests, result) => async (_profile, request) => {
    requests.push(request);
    return { backend: { id: "local" }, result: { schemaVersion: 1, ...result(request) } };
  };

  it("saves the agent and the prompt in place of a template, and names the capability", async () => {
    const requests = [];
    const report = await collectScheduleCommand({ ...create, backend: backendWith(),
      requestBackend: answering(requests, () => ({ schedule: { ...sends, revision: 1 } })) });

    expect(requests).toMatchObject([{ operation: "schedule.put", requiredCapabilities: ["schedule.put", AGENT_TARGETS] }]);
    expect(requests[0].body.agentPrompt).toEqual(sends.agentPrompt);
    expect(requests[0].body).not.toHaveProperty("runTemplate");
    expect(report.schedule.agentPrompt).toEqual(sends.agentPrompt);
    expect(formatScheduleCommand(report)).toContain("check-in\t1\tenabled\t0 * * * *\tUTC\t-\t-\tagent agent-work-3\tCheck-in");
  });

  it.each([
    ["a project", { projectId: "dure" }],
    ["a folder", { projectPath: "/srv/dure" }],
    ["a provider", { providerId: "claude" }],
    ["a model", { model: "claude-opus-5-5" }],
    ["permissions", { permissionMode: "skip_permissions" }],
    ["a workspace", { worktree: { kind: "project_root" } }],
  ])("refuses %s, which the agent has already", async (_label, option) => {
    const requests = [];
    const report = await collectScheduleCommand({ ...create, ...option, backend: backendWith(AGENT_TARGETS),
      requestBackend: answering(requests, () => ({ schedule: sends })) });

    expect(report.error?.code).toBe("backend_schedule_request_invalid");
    expect(requests).toEqual([]);
  });

  it("asks only a backend that has such schedules for them, and lists them beside the others", async () => {
    for (const [backend, asked] of [[backendWith(), []], [backendWith(AGENT_TARGETS), [AGENT_TARGETS]]]) {
      const requests = [];
      const requestBackend = answering(requests, ({ operation }) => operation === "schedule.list"
        ? { complete: true, schedules: [sends, starts] }
        : { schedule: operation === "schedule.delete" ? { ...sends, revision: 3, deletedAtMs: sends.updatedAtMs } : sends });
      const listed = await collectScheduleCommand({ action: "list", backend, requestBackend });
      await collectScheduleCommand({ action: "show", scheduleId: "check-in", backend, requestBackend });
      await collectScheduleCommand({ action: "delete", scheduleId: "check-in", expectedRevision: 2,
        idempotencyKey: "check-in-delete", backend, requestBackend });
      await collectScheduleCommand({ action: "occurrences", scheduleId: "check-in", backend,
        requestBackend: answering(requests, () => ({ occurrences: [] })) });

      expect(requests.map((request) => request.requiredCapabilities)).toEqual([
        ["schedule.list", ...asked], ["schedule.show", ...asked], ["schedule.delete", ...asked],
        ["schedule.occurrences", ...asked]]);
      expect(formatScheduleCommand(listed).split("\n").slice(1)).toEqual([
        "check-in\t2\tenabled\t0 * * * *\tUTC\t-\t-\tagent agent-work-3\tCheck-in",
        "daily-review\t2\tenabled\t0 * * * *\tUTC\toperations\tclaude\tisolated worktree\tCheck-in",
      ]);
    }
  });

  it.each([
    ["both targets", { ...sends, runTemplate: starts.runTemplate }],
    ["neither target", { ...sends, agentPrompt: undefined }],
    ["a prompt for no agent", { ...sends, agentPrompt: { prompt: "How is it going?" } }],
    ["more than the agent and the prompt", { ...sends, agentPrompt: { ...sends.agentPrompt, model: "claude-opus-5-5" } }],
  ])("refuses a schedule that names %s", async (_label, schedule) => {
    const report = await collectScheduleCommand({ action: "show", scheduleId: "check-in", backend: backendWith(AGENT_TARGETS),
      requestBackend: answering([], () => ({ schedule: JSON.parse(JSON.stringify(schedule)) })) });

    expect(report.error?.code).toBe("backend_schedule_payload_invalid");
  });

  it("says where each prompt stands, as its occurrence and its agent's state tell", async () => {
    const at = 1_700_000_000_000;
    const prompt = (idempotencyKey, more) => ({ schemaVersion: 2, scheduleId: "check-in", scheduleRevision: 2,
      trigger: { kind: "manual" }, idempotencyKey, launchState: "pending", agentId: worker.agentId,
      createdAtMs: at, updatedAtMs: at, ...more });
    const chat = (activity, attention) => ({ runtime: { state: "unavailable", errorCode: "schedule_runtime_not_native",
      conversation: { activity, attention }, observedAtMs: at } });
    const notSent = (errorCode) => ({ launchState: "failed", errorCode });
    const occurrences = [
      prompt("works", chat("working", "none")),
      prompt("asks", chat("waiting", "input_required")),
      prompt("limited", chat("waiting", "error")),
      prompt("sleeps", { runtime: { state: "unavailable", errorCode: "schedule_runtime_sleeping", observedAtMs: at } }),
      prompt("limit", { runtime: { state: "unavailable", errorCode: "schedule_runtime_sleeping", limitResetsAtMs: at + 60_000, observedAtMs: at } }),
      prompt("unread-limit", { runtime: { state: "unavailable", errorCode: "schedule_runtime_sleeping", limitResetsAtMs: "soon", observedAtMs: at } }),
      prompt("refused", { runtime: { state: "unavailable", errorCode: "schedule_runtime_repair_required", observedAtMs: at } }),
      prompt("login", { runtime: { state: "unavailable", errorCode: "schedule_runtime_repair_required", signedOut: true, observedAtMs: at } }),
      prompt("exited", { runtime: { state: "observed", lifecycle: "exited", activity: "waiting", attention: "none", observedAtMs: at,
        session: { sessionId: "session-1", workspaceId: "workspace-1", providerId: "codex", runnerPrincipal: "runner-1",
          runnerInstance: "instance-1", channelEpoch: "1", hostInstanceId: "host-1", terminalEpoch: "epoch-1" } } }),
      prompt("silent", { runtime: { state: "unavailable", errorCode: "hmux_host_unreachable", observedAtMs: at } }),
      prompt("unseen"),
      prompt("sent", { launchState: "started", operationId: "schedule-prompt-1" }),
      prompt("merged", notSent("schedule_prompt_merged")),
      prompt("withdrawn", notSent("schedule_prompt_withdrawn")),
      prompt("unconfirmed", notSent("agent_conversation_turn_unconfirmed")),
      prompt("outdated", notSent("schedule_prompt_outdated")),
      prompt("ended", notSent("schedule_agent_ended")),
      prompt("gone", notSent("schedule_agent_not_found")),
      prompt("other", notSent("schedule_store_unavailable")),
    ];
    const requests = [];
    const report = await collectScheduleCommand({ action: "occurrences", scheduleId: "check-in",
      backend: backendWith(AGENT_TARGETS, "schedule.runtime_observation_v1"),
      requestBackend: answering(requests, () => ({ occurrences })) });

    expect(requests[0].requiredCapabilities).toEqual(
      ["schedule.occurrences", "schedule.runtime_observation_v1", AGENT_TARGETS]);
    expect(formatScheduleCommand(report).split("\n").slice(1).map((line) => line.split("\t")[3])).toEqual([
      "Waiting for a turn of agent agent-work-3: it is working",
      "Waiting for a turn of agent agent-work-3: it has a question open",
      "Waiting for a turn of agent agent-work-3: it is stopped at an error or a limit",
      "Waiting for a turn of agent agent-work-3: it is asleep; if it stays so, dure runs resume agent-work-3 --confirm-restart --backend local wakes it",
      "Waiting for a turn of agent agent-work-3: its login is at its usage limit",
      "Waiting for a turn of agent agent-work-3: it is asleep; if it stays so, dure runs resume agent-work-3 --confirm-restart --backend local wakes it",
      "Waiting for a turn of agent agent-work-3: it couldn't be started; dure runtime get agent-work-3 --backend local says why",
      "Waiting for a turn of agent agent-work-3: it is signed out",
      "Waiting for a turn of agent agent-work-3: its terminal session has ended",
      "Waiting for a turn of agent agent-work-3: its runtime is changing or does not answer",
      "Waiting for a turn of agent agent-work-3",
      "Sent to agent agent-work-3",
      "Merged into an earlier prompt of this schedule that still waited for agent agent-work-3",
      "Not sent: it was withdrawn from the queue of agent agent-work-3 before a turn took it",
      "Message to agent agent-work-3: delivery is uncertain",
      "Not sent: while it waited for agent agent-work-3, its schedule was turned off or deleted, or came to send something else",
      "Not sent: agent agent-work-3 was ended or removed, so its schedule is off",
      "Not sent: the backend has no agent agent-work-3 to send to, so its schedule is off",
      "Not sent to agent agent-work-3: schedule_store_unavailable",
    ]);
  });

  it("keeps the agent when the schedule changes, and refuses a model it never had", async () => {
    const requests = [];
    const update = { scheduleId: "check-in", expectedRevision: 2, backend: backendWith(AGENT_TARGETS),
      requestBackend: answering(requests, ({ operation, body }) => ({ schedule: operation === "schedule.put"
        ? { ...sends, revision: 3, agentPrompt: body.agentPrompt } : sends })) };
    const report = await collectScheduleUpdate({ ...update, idempotencyKey: "reword", changes: { prompt: "What is left?" } });

    expect(requests.map((request) => request.requiredCapabilities)).toEqual([
      ["schedule.show", AGENT_TARGETS], ["schedule.put", AGENT_TARGETS]]);
    expect(requests[1].body.agentPrompt).toEqual({ agentId: worker.agentId, prompt: "What is left?" });
    expect(requests[1].body).not.toHaveProperty("runTemplate");
    expect(report.schedule).toMatchObject({ revision: 3, agentPrompt: { prompt: "What is left?" } });

    const refused = await collectScheduleUpdate({ ...update, idempotencyKey: "remodel", changes: { model: "claude-opus-5-5" } });
    expect(refused.error?.code).toBe("backend_schedule_request_invalid");
    expect(formatScheduleCommand(refused)).toBe("check-in sends its prompt to an agent that exists, which keeps its own model and effort: " +
      "set takes no --model or --effort for it. Nothing was changed.");
    expect(requests.map((request) => request.operation)).toEqual(["schedule.show", "schedule.put", "schedule.show"]);
  });

  const run = (fixture, args) => spawnSync(process.execPath, [cliPath, "schedule", ...args], {
    encoding: "utf8", env: { ...process.env, HOME: fixture.root, DURE_HOME: fixture.root,
      HMUX_DISCOVERY_ROOT: join(fixture.root, "hmux"), DURE_APP_CHANNEL: "stable",
      DURE_SCHEDULE_REQUEST_LOG: fixture.requestLog, PATH: `${fixture.bin}:${process.env.PATH}` },
  });
  const requested = (fixture) => existsSync(fixture.requestLog)
    ? readFileSync(fixture.requestLog, "utf8").trim().split("\n").map((line) => JSON.parse(line)) : [];
  it("advertises the schedule cleanup capability", () => {
    const manifest = JSON.parse(readFileSync(new URL("../cli/lib/control-plane-build-identity.json", import.meta.url), "utf8"));
    expect(manifest.identity.capabilities).toContain("schedule.cleanup_v1");
  });

  it("offers only prune and rejects the unreleased clean command without a request", () => {
    const fixture = installRemoteFixture();
    const help = run(fixture, ["--help"]);
    expect(help.stdout).toContain("dure schedule prune");
    expect(help.stdout).not.toContain("dure schedule clean");
    expect(help.stdout).toMatch(/finished/i);
    const prune = help.stdout.replace(/\s+/g, " ");
    for (const words of ["working", "written to", "managing", "by hand", "unsaved", "again", "disable the schedule first",
      "exit 0", "older backends", "without these protections"]) expect(prune.toLowerCase()).toContain(words);
    expect(run(fixture, ["clean", "nightly", "--yes"]).status).not.toBe(0);
    expect(requested(fixture)).toEqual([]);
  });

  it("previews one schedule as JSON on the selected SSH backend", () => {
    const fixture = installRemoteFixture({ capabilities: ["schedule.cleanup_v1", "schedule.progress_v1", "schedule.runtime_observation_v1"] });
    const result = run(fixture, ["prune", "nightly", "--backend", "remote", "--json"]);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ kind: "dure.schedules.prune", applied: false, scheduleId: "nightly",
      runs: [{ agentId: "agent-fixture", name: "Review", status: expect.stringContaining("sign-in required") }] });
    expect(requested(fixture).map(r => r.operation)).toEqual(["schedule.occurrences"]);
  });

  it.each([[], ["first", "second"], ["--all"], ["nightly", "--all"], ["nightly", "--all-backends"]])("requires exactly one schedule (%s)", (...args) => {
    const fixture = installRemoteFixture();
    const result = run(fixture, ["prune", ...args, "--yes"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toMatch(/schedule prune|--all/);
    expect(requested(fixture)).toEqual([]);
  });

  const selecting = ["agent_spawn.list", "agent_runtime.projection.inspect"];
  const checkIn = ["--id", "check-in", "--cron", "0 * * * *", "--backend", "remote"];

  it.each([
    ["create", "--cron", "0 * * * *", "run tests"],
    ["put", "--cron", "0 * * * *", "run tests"],
    ["set", "check-in", "--expected-revision", "1", "--disabled"],
    ["delete", "check-in", "--expected-revision", "1"],
    ["run-once", "check-in", "--expected-revision", "1"],
  ])("refuses an empty or missing retry key before schedule %s", (...args) => {
    const fixture = installRemoteFixture();
    for (const value of [[], [""], ["--json"]]) {
      const result = run(fixture, [...args, "--backend", "remote", "--idempotency-key", ...value]);
      expect(requested(fixture).map(({ operation }) => operation)).toEqual([]);
      expect(result.status).toBe(2);
      expect(result.stderr).toContain("--idempotency-key needs a nonempty key.");
    }
  });

  it.each([
    ["create", "--space", "api"],
    ["put", "--setup-command", "echo setup"],
    ["create", "--branch", "topic"],
    ["set", "--space", "api"],
  ])("refuses a foreign flag in schedule %s instead of dropping %s and its value", (action, flag, value) => {
    const fixture = installRemoteFixture();
    const args = action === "set" ? ["check-in", "--expected-revision", "1", "--prompt", "run tests"]
      : ["--cron", "0 * * * *", "run", "tests"];
    const result = run(fixture, [action, "--backend", "remote", ...args, flag, value]);
    expect(requested(fixture).map(({ operation }) => operation)).toEqual([]);
    expect(result.status).toBe(2);
    expect(result.stderr).toContain(`Unknown flag ${flag}.`);
  });

  it("selects the agent as the other backend commands do and saves its whole ID", () => {
    const fixture = installRemoteFixture({ capabilities: [...selecting, AGENT_TARGETS], runs: [worker] });
    const result = run(fixture, ["create", "--agent", "work-3", ...checkIn, "--json", "How", "is", "it", "going?"]);

    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout).schedule.agentPrompt).toEqual(sends.agentPrompt);
    const requests = requested(fixture);
    expect(requests.map((request) => request.operation)).toEqual(["agent_spawn.list", "schedule.put"]);
    expect(requests[1]).toMatchObject({ expected: { requiredCapabilities: [AGENT_TARGETS, "schedule.put"] },
      body: { scheduleId: "check-in", enabled: true, agentPrompt: sends.agentPrompt } });
    expect(requests[1].body).not.toHaveProperty("runTemplate");
  });

  it("keeps the generated schedule ID when create is retried with the printed key", () => {
    const fixture = installRemoteFixture({ capabilities: [...selecting, AGENT_TARGETS], runs: [worker] });
    const args = ["create", "--agent", "work-3", "--cron", "0 * * * *", "--backend", "remote", "How is it going?"];
    const first = run(fixture, args);
    expect(first.status, first.stderr).toBe(0);
    const key = first.stderr.match(/Retry key: (\S+)/)?.[1];
    expect(key).toBeTruthy();
    const retry = run(fixture, [...args, "--idempotency-key", key]);
    expect(retry.status, retry.stderr).toBe(0);
    const fresh = run(fixture, args);
    expect(fresh.status, fresh.stderr).toBe(0);

    const puts = requested(fixture).filter(({ operation }) => operation === "schedule.put");
    expect(puts).toHaveLength(3);
    expect(puts[0].body.idempotencyKey).toBe(key);
    expect(puts[1].body).toEqual(puts[0].body);
    expect(puts[2].body.scheduleId).not.toBe(puts[0].body.scheduleId);
  });

  it("saves nothing for an agent the backend doesn't have, and says so", () => {
    const fixture = installRemoteFixture({ capabilities: [...selecting, AGENT_TARGETS], runs: [worker] });
    const result = run(fixture, ["create", "--agent", "nobody", ...checkIn, "How is it going?"]);

    expect(result.status).toBe(2);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("on backend remote matches nobody");
    expect(requested(fixture).map((request) => request.operation)).not.toContain("schedule.put");

    const report = JSON.parse(run(fixture, ["create", "--agent", "nobody", ...checkIn, "--json", "How is it going?"]).stdout);
    expect(report).toMatchObject({ kind: "dure.schedules.error", error: { code: "run_not_found" } });
  });

  it("lists each agent a name fits, with the command that saves the schedule for only it", () => {
    const twin = { ...worker, agentId: "agent-work-4", operationId: "spawn-work-4", createdAtMs: 3, updatedAtMs: 4 };
    const fixture = installRemoteFixture({ capabilities: [...selecting, AGENT_TARGETS], runs: [worker, twin] });
    const result = run(fixture, ["create", "--agent", "work-3", ...checkIn, "How is it going?"]);

    expect(result.status).toBe(2);
    expect(result.stderr).toContain("2 Runs match work-3. Retry with one of them:\n");
    for (const agentId of [worker.agentId, twin.agentId]) {
      expect(result.stderr).toContain(
        `    dure schedule create --agent ${agentId} --id check-in --cron '0 * * * *' --backend remote -- 'How is it going?'\n`);
    }
    expect(result.stderr.endsWith("No schedule was saved.\n")).toBe(true);
    expect(requested(fixture).map((request) => request.operation)).not.toContain("schedule.put");
  });

  it("says a backend can't send to an agent before it looks one up", () => {
    const fixture = installRemoteFixture({ capabilities: selecting, runs: [worker] });
    const result = run(fixture, ["create", "--agent", "work-3", ...checkIn, "How is it going?"]);

    expect(result.status).toBe(2);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("The selected backend can't send a schedule's prompt to an agent that exists. ");
    const report = JSON.parse(run(fixture, ["create", "--agent", "work-3", ...checkIn, "--json", "How is it going?"]).stdout);
    expect(report).toMatchObject({ kind: "dure.schedules.error", error: { code: "backend_capability_unsupported" } });
    expect(requested(fixture)).toEqual([]);
  });

  it.each([
    ["no agent", ["--agent", "", "check in"]],
    ["a project", ["--agent", "work-3", "--project", "dure", "check in"]],
    ["a folder", ["--agent", "work-3", "--path", "/srv/dure", "check in"]],
    ["a provider", ["--agent", "work-3", "--provider", "codex", "check in"]],
    ["a model", ["--agent", "work-3", "--model", "gpt-6-astra", "check in"]],
    ["an effort", ["--agent", "work-3", "--effort", "high", "check in"]],
    ["a workspace", ["--agent", "work-3", "--no-worktree", "check in"]],
    ["permissions", ["--agent", "work-3", "--skip-permissions", "check in"]],
  ])("refuses %s with --agent before contacting the backend", (_label, args) => {
    const fixture = installRemoteFixture({ capabilities: [...selecting, AGENT_TARGETS], runs: [worker] });
    const result = run(fixture, ["create", ...checkIn, ...args]);

    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("dure schedule create");
    expect(requested(fixture)).toEqual([]);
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
    const typo = run(["--project", "dure", "--cron", "0 9 * * *", "--backend", "remote", "hello", "--timezon", "UTC", "--json"]);
    expect(typo.status).toBe(2);
    expect(typo.stderr).toContain("Unknown flag --timezon. Did you mean --timezone?");
    expect(existsSync(fixture.requestLog)).toBe(false);
    for (const flag of ["--name=Fix phone", "-w=phone"]) {
      const result = run(["--project", "dure", "--cron", "0 9 * * *", "--backend", "remote", flag, "fix it"]);
      expect(result.status).toBe(2);
      expect(result.stderr).toContain(`Unknown flag ${flag}.`);
      expect(existsSync(fixture.requestLog)).toBe(false);
    }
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
      [["--", "--timezon", "UTC"], "--timezon UTC"],
      [["--dry-run is a flag"], "--dry-run is a flag"],
      [["--", "run", "ls", "-a"], "run ls -a"],
    ]) {
      const result = run(["--project", "dure", "--cron", "0 9 * * *", "--backend", "remote", "--json", ...args]);
      expect(result.status, result.stderr).toBe(0);
      expect(JSON.parse(result.stdout).schedule.runTemplate.prompt).toBe(text);
      rmSync(fixture.requestLog);
    }
  });
});

it("explains an unsupported model on save and on a stored run", () => {
  const code = "model_selection_unsupported";
  const sentence = "The selected provider does not accept a model selection for this launch.";
  expect(formatScheduleCommand({ kind: "dure.schedules.error", error: { remoteCode: code } })).toContain(sentence);
  expect(formatScheduleCommand({
    kind: "dure.schedules.inspect",
    occurrence: { idempotencyKey: "run", launchState: "failed", errorCode: code },
  })).toContain(sentence);
});
