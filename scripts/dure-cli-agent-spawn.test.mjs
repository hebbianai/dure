import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { parseLaunchArgs } from "../cli/lib/cli-options.mjs";
import { runPermissions, runUsageProblem } from "../cli/lib/run-usage.mjs";
import { occurrenceStatus } from "../cli/lib/schedule-client.mjs";
import { startSupport } from "../cli/lib/agent-start-query.mjs";
import { accountRefusal, spawnUnavailableText } from "../cli/lib/spawn-credential-refusal.mjs";
import { spawnFailureDetail } from "../cli/lib/agent-spawn-refusals.mjs";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "node:http";
import { createServer as createTcpServer } from "node:net";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  adoptExistingCheckout,
  canonicalNativeReceipt,
  dedicatedWorkspaceEvidence,
  promptDigest,
  receipt,
  request,
  succeededNativeReceipt,
  loginGatedNativeReceipt,
  loginRefusedStructuredReceipt,
  trustGatedNativeReceipt,
  succeededStructuredReceipt,
  worktree,
} from "./fixtures/agent-spawn-receipts.mjs";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { agentRunExitCode, collectAgentRun, formatAgentRun } from "../cli/lib/agent-run.mjs";
import { createPreviewWait } from "../cli/lib/agent-spawn-preview.mjs";
import { leadRunPrompt } from "../cli/lib/lead-run-prompt.mjs";
import { runReceiptGuidance } from "../cli/lib/run-presentation.mjs";
import { recordedStartupGate, stoppedAtStartupGate } from "../cli/lib/run-startup-gate.mjs";
import {
  agentSpawnLaunchProjection,
  agentSpawnQueryExitCode,
  collectAgentSpawnQuery,
  DEFAULT_AGENT_SPAWN_APPLY_DEADLINE_MS,
  MAX_AGENT_SPAWN_APPLY_DEADLINE_MS,
} from "../cli/lib/agent-spawn-query.mjs";
import { formatAgentSpawnQuery } from "../cli/lib/spawn-receipt-text.mjs";
import {
  presentAgentRunRuntime,
  resolveRunPresentationTarget,
  runReceiptSummary,
} from "../cli/lib/run-presentation.mjs";

// What the backend really answers: kept_place_tests.rs holds it to this file.
const KEPT_PLACES = JSON.parse(readFileSync(new URL("../crates/dure-app/control-plane/src/workflow_tests/kept_places.json", import.meta.url), "utf8"));
const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const temporaryRoots = [];
const prompt = "never serialize this prompt";
const FUNCTIONAL_DEADLINE_MS = 10_000;

afterEach(() => {
  for (const root of temporaryRoots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

function temporaryRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-agent-spawn-"));
  temporaryRoots.push(root);
  return root;
}

function managedPresentationPane({
  id = "agent:source",
  sessionId = "source-session",
  workspaceId = "source-workspace",
} = {}) {
  return {
    id,
    type: "agent",
    component: "agent",
    agentId: "source",
    binding: {
      schemaVersion: 1,
      runtime: "hmux_managed_v1",
      source: "local",
      hostId: "local",
      workspaceId,
      sessionId,
    },
  };
}

function clientPresentation(spaces) {
  return {
    schemaVersion: 2,
    complete: true,
    spaces: spaces.map((space) => ({
      ...space,
      windowLabel:
        space.windowLabel ??
        (space.kind === "popout" ? `win-popout-${space.id}` : "main"),
    })),
    limits: {
      maxSpaces: 64,
      maxPanesPerSpace: 128,
      maxTotalPanes: 512,
    },
    truncation: {
      spaces: false,
      panes: false,
      omittedSpaceCount: 0,
      omittedPaneCount: 0,
    },
  };
}

function profile(id = "remote-a") {
  return {
    id,
    transport: {
      kind: "ssh",
      host: "dev.example.test",
      port: 2222,
      user: "dev",
    },
    expected: { capabilities: ["agent_spawn.preview.v2", "agent_spawn.status"] },
    deadlineMs: 2_500,
  };
}


function backendResult(result) {
  return {
    backend: {
      id: "remote-a-backend",
      generation: "remote-a-generation-1",
      protocol: { major: 1, minor: 0 },
      capabilities: ["agent_spawn.preview.v2", "agent_spawn.status"],
      observedAtMs: Date.now(),
    },
    result,
  };
}

describe("agent spawn query contract", () => {
  it("rejects a cloud or existing checkout receipt when New was left to choose a local worktree", async () => {
    const backend = { profile: { ...profile(), expected: { capabilities: ["agent_spawn.start.v1"] } } };
    for (const value of [succeededStructuredReceipt(request({ worktree: { kind: "cloud" } })),
      adoptExistingCheckout(succeededStructuredReceipt())]) {
      value.plan.request.agentNameSupplied = true;
      const report = await collectAgentSpawnQuery({
        ...request({ worktree: undefined }), action: "preview", newAgent: true, prompt, backend,
        requestBackend: async () => backendResult({ schemaVersion: 1, receipt: value,
          place: { kind: "project", path: "/repo" }, conversation: null }),
      });
      expect(report.error.code).toBe("backend_agent_spawn_identity_mismatch");
    }
  });

  it("requires a worktree for legacy preview and a dedicated one for setup", async () => {
    const requestBackend = vi.fn();
    for (const options of [{ newAgent: false }, { newAgent: true, setupCommand: "prepare" }]) {
      const report = await collectAgentSpawnQuery({
        ...request({ worktree: undefined }), action: "preview", prompt, ...options, backend: { profile: profile() }, requestBackend,
      });
      expect(report.error.code).toBe("agent_spawn_request_invalid");
    }
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("accepts a selected-checkout preview and reads its durable receipt", async () => {
    const value = adoptExistingCheckout(succeededNativeReceipt());
    const policy = value.plan.request.worktree;
    const reference = {
      canonicalPath: policy.instance.canonicalPath, gitCommonDir: policy.instance.gitCommonDir,
      gitDir: policy.instance.gitDir, branch: policy.branch, head: policy.base_commit_sha,
    };
    const report = await collectAgentSpawnQuery({
      action: "preview",
      ...request({ worktree: { kind: "existing_checkout", reference } }),
      prompt,
      backend: { profile: profile() },
      requestBackend: async () => backendResult({ schemaVersion: 1, receipt: value }),
    });
    expect(report).toMatchObject({ receipt: value });
    expect(agentSpawnLaunchProjection(value.plan, value.completed[0].evidence)?.workspace).toEqual({
      kind: "existing_checkout", branch: reference.branch, rootPath: reference.canonicalPath,
    });
  });

  it("reads backend-owned checkout evidence without changing the spawn request", async () => {
    const value = succeededStructuredReceipt();
    value.checkoutRegistration = {
      repositoryPath: "/repo",
      instance: {
        schemaVersion: 1,
        canonicalPath: "/repo/.worktrees/codex-1",
        gitCommonDir: "/repo/.git",
        gitDir: "/repo/.git/worktrees/codex-1",
        instanceToken: `dwt1_${"a".repeat(32)}`,
      },
    };
    const calls = [];
    const report = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile: profile() },
      requestBackend: async (_profile, request) => {
        calls.push(request);
        return backendResult({ schemaVersion: 1, receipt: value });
      },
    });
    expect(report).toMatchObject({ found: true, receipt: value });
    expect(calls).toHaveLength(1);
    expect(calls[0].body).toEqual({ schemaVersion: 1, operationId: value.operationId });
  });

  it("normalizes both durable legacy and canonical native launch plans", () => {
    const legacy = receipt().plan;
    const canonical = canonicalNativeReceipt().plan;
    const legacyProjection = agentSpawnLaunchProjection(
      legacy,
      dedicatedWorkspaceEvidence(legacy),
    );
    const canonicalProjection = agentSpawnLaunchProjection(
      canonical,
      dedicatedWorkspaceEvidence(canonical),
    );

    expect(legacyProjection?.launch).toEqual({
      interactionProfile: "native_cli",
      sessionId: legacy.sessionId,
      runtime: legacy.runtime,
    });
    expect(canonicalProjection?.launch).toEqual(canonical.launch);
  });

  it("binds a dedicated lease directory to the immutable branch", () => {
    const plan = receipt().plan;
    const evidence = {
      stage: "worktree",
      workspace_id: plan.workspaceId,
      disposition: "created_dure_owned",
      lease: {
        lease_id: `workspace-lease:${plan.workspaceId}`,
        directory_name: "codex-1",
        retirement_id: `workspace-retire:${plan.workspaceId}`,
      },
    };

    expect(agentSpawnLaunchProjection(plan, evidence)?.workspace).toEqual({
      kind: "dedicated",
      branch: "agent/codex-1",
      directoryName: "codex-1",
    });
    expect(
      agentSpawnLaunchProjection(plan, {
        ...evidence,
        lease: { ...evidence.lease, directory_name: "another-directory" },
      }),
    ).toBeNull();
  });

  it("accepts a complete structured receipt without projecting an Hmux runtime", async () => {
    const value = succeededStructuredReceipt(
      request({ providerConversationRef: "threads/2026-08-30:turn_1" }),
    );
    const report = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () => backendResult({ schemaVersion: 1, receipt: value }),
    });

    expect(report).toMatchObject({
      kind: "dure.agent_spawn.status",
      found: true,
      receipt: { state: "succeeded" },
    });
    expect(
      agentSpawnLaunchProjection(value.plan, value.completed[0].evidence)?.launch,
    ).toEqual({ interactionProfile: "structured_protocol" });
    expect(formatAgentSpawnQuery(report)).toContain(
      "interaction\tstructured_protocol",
    );
    expect(formatAgentSpawnQuery(report)).not.toContain("undefined");
  });

  it("reads a fork's receipt and refuses one whose start names another source", async () => {
    const value = succeededNativeReceipt();
    const fork = { sourceConversationRef: "source" };
    Object.assign(value.plan.request, { interactionPreference: "native_cli", providerConversationFork: fork });
    const { inputs } = value.completed[1];
    inputs.provider_conversation_fork = fork;
    const read = () => collectAgentSpawnQuery({
      action: "status", idempotencyKey: value.plan.request.idempotencyKey, backend: { profile: profile() },
      requestBackend: async () => ({ result: { schemaVersion: 1, receipt: value } }),
    });
    expect((await read()).receipt?.plan.request.providerConversationFork).toEqual(fork);
    inputs.provider_conversation_fork = { sourceConversationRef: "other" };
    expect((await read()).receipt).toBeUndefined();
  });

  it.each(["--cloud", "--cloud-if-possible"])("refuses private text with %s without echoing it", async (option) => {
    const root = temporaryRoot();
    const { profile, socketPath } = managedLocalCatalog(root, ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1",
      "agent_spawn.cloud.v1", "agent_spawn.choose_place.v1", "agent_spawn.cloud_task_private.v1"], { backendId: "fixture" });
    const findings = [{ kind: "home_path", line: 12 }];
    const backend = localBackendServer(profile, () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "cloud_task_private", disposition: "terminal", details: { findings } },
      });
    });
    try {
      await listen(backend.server, socketPath);
      const run = (...flags) => runCliAsync(root, ["run", option, "--provider", "codex", "--project", "dure",
        "--no-parent", ...flags, "Read /home/lunarbird"], { HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery") });
      const first = await run();
      expect(first.status).not.toBe(0);
      expect(first.stdout + first.stderr).toContain(`This task wasn't sent to Codex Cloud. Line 12 has a home folder path. Change the text and run the command again, or use --here instead of ${option} to run it on this computer.`);
      findings.push({ kind: "email", line: 30 });
      const second = await run("--idempotency-key", "supplied");
      expect(second.stdout + second.stderr).toContain("Line 12 has a home folder path, line 30 an email address.");
      expect(second.stdout + second.stderr).toContain("new --idempotency-key");
      const json = await run("--json");
      expect(JSON.parse(json.stdout).error).toMatchObject({ remoteCode: "cloud_task_private", findings });
      for (const result of [first, second]) expect(result.stdout + result.stderr).toContain("Only a person can send it as it is, in Dure.");
      expect(JSON.parse(json.stdout).error.message.endsWith("Only a person can send it as it is, in Dure.")).toBe(true);
      for (const result of [first, second, json]) expect(result.stdout + result.stderr).not.toContain("lunarbird");
      if (option === "--cloud-if-possible") {
        expect(backend.requests.map(({ operation }) => operation)).toEqual(Array(3).fill("agent_spawn.choose_place"));
        expect(backend.requests[0].body.note).toBe("Read /home/lunarbird");
      }
    } finally { await new Promise((resolve) => backend.server.close(resolve)); }
  });

  it.each([["cloud_cli_missing", "Install"], ["cloud_cli_old", "Update to"]])(
    "explains the required Cloud CLI for %s", async (code, action) => {
      const report = await collectAgentSpawnQuery({
        action: "status", idempotencyKey: "spawn-request-1", backend: { profile: profile() },
        requestBackend: async () => {
          throw new BackendTransportError("backend_transport_remote_error", { details: { code, message: "private path" } });
        },
      });
      expect(formatAgentSpawnQuery(report)).toContain(`${action} Codex CLI 0.179.0 or later`);
      expect(JSON.stringify(report)).not.toContain("private path");
    });

  it.each([true, false])("quotes a refused cloud start and explains a supplied key (%s)", async (supplied) => {
    const root = temporaryRoot();
    const { profile, socketPath } = managedLocalCatalog(root, ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1",
      "agent_spawn.cloud.v1", "agent_spawn.choose_place.v1"], { backendId: "fixture" });
    let applied;
    const backend = localBackendServer(profile, ({ operation, body }) => {
      if (operation === "agent_spawn.choose_place") return { schemaVersion: 1, destination: { kind: "cloud", refused: {
        agentId: applied.plan.agentId, operationId: applied.operationId, code: "cloud_start_refused", alternative: "spare",
      } } };
      const { note, place, name, prepareOnly, ...settings } = body;
      applied = succeededStructuredReceipt({ ...settings, agentName: name, agentNameSupplied: true,
        projectId: place.projectId, promptDigest: "sha256:" + createHash("sha256").update(note).digest("hex") });
      const preview = receipt(applied.plan.request);
      preview.plan = applied.plan;
      applied.state = "retry_required";
      applied.recovery = { kind: "retry_required", stage: "structured_prompt_delivery", failed_attempt: 1,
        inputs: applied.completed.pop().inputs, error_code: "cloud_start_refused", error_detail: "<b>not today</b>" };
      return { schemaVersion: 1, receipt: prepareOnly ? preview : applied,
        place: { kind: "project", projectId: place.projectId, path: root },
        conversation: prepareOnly ? null : { conversation: "personal-start", seq: 1 } };
    });
    try {
      await listen(backend.server, socketPath);
      const result = await runCliAsync(root, ["run", "--cloud", "--provider", "codex", "--project", "dure",
        "--name", "worker", "--no-parent", ...(supplied ? ["--idempotency-key", "given"] : []), prompt],
      { HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery") });
      expect(result.status, result.stdout + result.stderr).toBe(1);
      expect(result.stdout).toContain("Codex Cloud didn't start this task. Codex said: “<b>not today</b>”");
      expect(result.stdout.match(/<b>not today<\/b>/g)).toHaveLength(1);
      expect(result.stdout).toContain("Login “spare” has room. To start it there, run the same command with --account spare.");
      expect(result.stdout.includes("new --idempotency-key")).toBe(supplied);
      expect(backend.requests.filter(({ operation }) => operation === "agent_spawn.choose_place")
        .map(({ body }) => body.idempotencyKey)).toEqual([applied.plan.request.idempotencyKey]);
    } finally { await new Promise((resolve) => backend.server.close(resolve)); }
  });

  it("says only that the cloud didn't start a task when Codex said nothing", () => {
    const request = { providerId: "codex", worktree: { kind: "cloud" } };
    const recovery = { stage: "structured_prompt_delivery", error_code: "cloud_start_refused" };
    expect(runReceiptGuidance({ receipt: { plan: { request }, recovery } })).toBe("Codex Cloud didn't start this task.");
  });

  it("names the need for a new key even when no other login has room", () => {
    const request = { providerId: "codex", worktree: { kind: "cloud" } };
    const recovery = { stage: "structured_prompt_delivery", error_code: "cloud_start_refused" };
    const receipt = { plan: { request }, recovery };
    expect(runReceiptGuidance({ receipt, cloudRefusal: { suppliedKey: true } }))
      .toBe("Codex Cloud didn't start this task. Use a new --idempotency-key.");
  });

  it("explains the cloud task limit without telling the person to fix setup or replay the task", () => {
    const request = { providerId: "codex", worktree: { kind: "cloud" } };
    const recovery = { stage: "structured_prompt_delivery", error_code: "cloud_task_limit" };
    const advice = runReceiptGuidance({ receipt: { plan: { request }, recovery } });
    expect(advice).toContain("Codex Cloud can't take more tasks on this login right now.");
    expect(advice).not.toContain("thread");
    expect(advice).not.toContain("new --idempotency-key");
  });

  it("names the login with room in a task limit refusal before a plan", async () => {
    const report = await collectAgentSpawnQuery({
      action: "status", idempotencyKey: "spawn-request-1", backend: { profile: profile() },
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "cloud_task_limit", alternative: "spare", message: "private path" },
        });
      },
    });
    expect(formatAgentSpawnQuery(report)).toContain("Login “spare” has room.");
    expect(JSON.stringify(report)).not.toContain("private path");
  });

  it("names the step a cloud start is missing, whose it is and what it means", async () => {
    const report = (code, over = {}, stage = "structured_prompt_delivery") => {
      const request = { providerId: "codex", idempotencyKey: "spawn-request-1", worktree: { kind: "cloud" }, ...over };
      const recovery = { stage, error_code: code };
      return { receipt: { plan: { request }, recovery }, source: { profileId: "local" } };
    };
    const said = runReceiptGuidance(report("cloud_sign_in"));
    expect(said).toContain("Codex Cloud couldn't start this task: Codex needs a ChatGPT sign-in");
    expect(said).toContain("sign in on the backend's computer with ");
    expect(said).toContain("Only a person does this step.");
    expect(said).toContain("Their code goes to OpenAI, and they use up that account's usage.");
    expect(said).toContain("run the command again with a new --idempotency-key");
    const registered = { executionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "g" } };
    expect(runReceiptGuidance(report("cloud_sign_in", registered))).toContain("sign in to account work again");
    expect(runReceiptGuidance(report("cloud_environment_unavailable", registered)))
      .toContain("dure run --cloud --list-environments --account work --backend local and choose one with --env NAME");
    // An agent that didn't launch goes on with its key: a new one would leave two.
    const unlaunched = runReceiptGuidance(report("cloud_claude_github", {}, "structured_launch"));
    expect(unlaunched).toContain("run the same command with --idempotency-key spawn-request-1");
    expect(unlaunched).not.toContain("a new --idempotency-key");
    expect(runReceiptGuidance(report("cloud_environment_unavailable"))).toContain("https://chatgpt.com/cloud-environments/new");
    // Not a step of the person's, and not a cloud start.
    expect(runReceiptGuidance(report("cloud_turn_failed"))).toBeNull();
    expect(runReceiptGuidance(report("cloud_sign_in", { worktree: { kind: "none" } }))).toBeNull();
    // The backend refuses these before it records a Run.
    const refused = await collectAgentSpawnQuery({
      action: "status", idempotencyKey: "spawn-request-1", backend: { profile: profile() },
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: "cloud_claude_github", message: "private path" } });
      },
    });
    expect(formatAgentSpawnQuery(refused)).toContain("gh auth login was done with a GitHub account that may read");
    expect(formatAgentSpawnQuery(refused)).toContain("Their code goes to Anthropic");
    expect(JSON.stringify(refused)).not.toContain("private path");
  });

  it.each(["acc-work", null])("names the Antigravity login with its first setup open (%s)", async (id) => {
    const executionProfile = id ? { kind: "credential_reference", reference_id: id, credential_generation: "generation-1" }
      : { kind: "provider_default" };
    const report = await collectAgentSpawnQuery({
      action: "preview",
      ...request({ providerId: "antigravity", executionProfile }),
      backend: { profile: profile() },
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: remoteRefusalDetails(profile(), { code: "antigravity_first_setup_open",
            message: "/private/other@example.com", details: { disposition: "terminal", ...(id && { accountId: id, accountName: "Work login" }) } }),
        });
      },
    });
    const words = "Antigravity's first setup is still open for " + (id ? "Work login" : "the default account") +
      ". Start this one as a Chat (--runtime chat).";
    expect(report.error.message).toBe(words);
    expect(formatAgentSpawnQuery(report)).toContain(words);
    expect(JSON.stringify(report)).not.toContain("other@example.com");
  });

  it("explains first setup for a schedule and a refused move", () => {
    const code = "antigravity_first_setup_open";
    const message = "Nothing changed. Antigravity's first setup is still open for Work login. Start an agent on it without a task and answer its questions in its terminal. Then try again.";
    expect(remoteRefusalDetails(profile(), { code, message,
      details: { disposition: "terminal", accountName: "Work login", accountId: "acc-work", unchanged: true },
    }).remoteMessage).toBe(message);
    expect(occurrenceStatus({ launchState: "failed", errorCode: code })).toContain("Antigravity's first setup");
    expect(occurrenceStatus({ launchState: "pending", agentId: "resting", runtime: {
      state: "unavailable", errorCode: code, observedAtMs: 1,
    } })).toBe("Waiting for a turn of agent resting: Antigravity's first setup is still open");
  });

  it("names the planned login when first setup opens between preview and apply", async () => {
    const executionProfile = { kind: "credential_reference", reference_id: "work", credential_generation: "g" };
    const { report } = await collectAgentRun({
      ...request({ providerId: "antigravity", executionProfile }), prompt,
      backend: { profile: profile() },
      requestBackend: async (_, { operation, body }) => {
        if (operation === "agent_spawn.preview") return backendResult({ schemaVersion: 1, receipt: receipt(body) });
        throw new BackendTransportError("backend_transport_remote_error", {
          details: remoteRefusalDetails(profile(), { code: "antigravity_first_setup_open",
            details: { disposition: "terminal", accountId: "work", accountName: "Work login" } }),
        });
      },
    });
    expect(report.action).toBe("apply");
    expect(formatAgentRun(report)).toContain("Antigravity's first setup is still open for Work login.");
  });

  it("explains the Windows sign-in limit in both text and JSON when a backend refuses a start", () => {
    const remoteCode = "credential_multiple_accounts_unsupported";
    const error = { code: "backend_transport_remote_error", remoteCode, message: "the backend rejected the request" };
    const message = "On Windows, only Codex and Claude can have more than one account for now. Other agents use this computer's sign-in. " +
      "Run the command again without --account.";
    expect(accountRefusal(remoteCode, error.message)?.message).toBe(message);
    expect(accountRefusal(remoteCode, error.message, { providerId: "antigravity" })?.message).toBe(message);
    // This release knows that these two can, so the backend that refused is older.
    for (const providerId of ["codex", "claude"]) {
      expect(accountRefusal(remoteCode, error.message, { providerId })?.message)
        .toContain(`The backend predates several ${providerId} accounts on Windows. Update Dure there`);
    }
    expect(spawnUnavailableText(error)).toBe(`Dure agent spawn unavailable: ${remoteCode}\n${message}`);
    const json = JSON.parse(JSON.stringify(spawnFailureDetail({ ...error })));
    expect(json).toEqual({ code: "backend_transport_remote_error", remoteCode, message });
  });

  it("names the one folder or file that others may change, and nothing else of the backend's text", () => {
    const code = "credential_changeable_by_others";
    const backend = readFileSync(new URL("../crates/dure-app/provider-profile/src/lib.rs", import.meta.url), "utf8");
    const said = "Other accounts on this computer may change {what}. Take their access away";
    expect(backend).toContain(said);
    const start = (what) => accountRefusal(code, `${said.replace("{what}", what)} under its Properties, Security.`).message;
    for (const named of ["config.toml in codex-work", "codex-워크 in accounts", "codex-काम in accounts", ".claude.json in claude-work",
      "Dure's own folder .dure", "your user folder's .codex"]) {
      expect(start(named)).toBe(`Other accounts on this computer may change ${named}, so nothing was started. ` +
        "Take their access away under its Properties, Security. Check the settings there for anything you didn't " +
        "add, then run the command again.");
    }
    const elsewhere = accountRefusal(code, `${said.replace("{what}", "config.toml in codex-work")} now.`, { backendId: "vm" });
    expect(elsewhere.message).toContain("Other accounts on backend vm's computer may change config.toml in codex-work, so");
    const general = accountRefusal(code).message;
    expect(general).toContain("may change what this account uses, so nothing was started. Look under Properties");
    for (const other of ["a file in C:\\Users\\me", "x in y; run this", "a\u001b[31m in b", "the sign-in", ""]) {
      expect(start(other), other).toBe(general);
    }
  });

  it("says what a refused account login means instead of a bare backend refusal", () => {
    const refused = (remoteCode) => formatAgentSpawnQuery({ kind: "dure.agent_spawn.error",
      error: { code: "backend_transport_remote_error", remoteCode, message: "the backend rejected the request" } });
    expect(refused("provider_account_login_exposed")).toBe("Dure agent spawn unavailable: " +
      "provider_account_login_exposed\nThe account's sign-in can be read by other users of this computer, so " +
      "Dure won't start the provider with it. Sign the account in again with dure accounts add, or remove it " +
      "with dure accounts remove.");
    expect(refused("credential_changeable_by_others")).toContain("Take the other accounts' access away, check the settings for anything you didn't add, then run");
    expect(refused("credential_overlay_unwritable")).toContain("Dure couldn't write the account's settings files.");
    expect(refused("credential_overlay_home_unreadable")).toContain("settings file has a mistake in it");
    expect(refused("credential_overlay_io")).toContain("read and enter");
    expect(refused("credential_overlay_source_untrusted")).toContain("backend user owns them");
    // Codex was asked before the Run was recorded (#3532).
    expect(refused("codex_app_server_credential_unavailable")).toContain("nothing was started. Sign in to it");
    expect(refused("codex_app_server_credential_unavailable")).toContain("--account ACCOUNT");
    expect(refused("codex_app_server_credential_stale")).toContain("using a different sign-in than the account's");
    expect(refused("provider_credential_profile_unavailable")).toBe("Dure agent spawn unavailable: " +
      "provider_credential_profile_unavailable\nthe backend rejected the request");
  });

  it.each(["credential_overlay_wrong_type", "credential_overlay_wrong_target"])(
    "explains a blocked account in text and JSON for %s", async (code) => {
      const report = await collectAgentSpawnQuery({
        action: "status",
        idempotencyKey: "spawn-request-1",
        backend: { profile: profile() },
        requestBackend: async () => {
          throw new BackendTransportError("backend_transport_remote_error", {
            details: { code, message: "private locator" },
          });
        },
      });
      expect(report.error.remoteCode).toBe(code);
      expect(report.error.message).toContain("dure accounts add PROVIDER --name NEW_NAME");
      expect(report.error.message).toContain("Leave it intact");
      expect(report.error.message).toContain("omit --idempotency-key or use a new key");
      expect(formatAgentSpawnQuery(report)).toContain(report.error.message);
      expect(JSON.stringify(report)).not.toContain("private locator");
    },
  );

  it.each(["credential_overlay_wrong_type", "credential_overlay_wrong_target"])(
    "names the entries of the account folder the backend lists, and what to do, for %s (#2733)", async (code) => {
      const report = await collectAgentSpawnQuery({
        action: "status",
        idempotencyKey: "spawn-request-1",
        backend: { profile: profile() },
        requestBackend: async () => {
          // As the transport keeps a backend's refusal.
          throw new BackendTransportError("backend_transport_remote_error", {
            details: remoteRefusalDetails(profile(), { code, message: `${code}: the account folder has its own ` +
              "skills and history.jsonl where Dure links the shared ones from the provider's home; leave them " +
              "intact; use another account or add a new one" }),
          });
        },
      });
      const said = "The account folder has its own skills and history.jsonl where Dure links the shared ones " +
        "from the provider's home; leave them intact; use another account or add a new one.";
      expect(report.error).toMatchObject({ remoteCode: code, message: said });
      expect(formatAgentSpawnQuery(report)).toBe(`Dure agent spawn unavailable: ${code}\n${said}`);
      // Any other remote text stays private.
      expect(remoteRefusalDetails(profile(), { code, message: `${code}: private locator` }))
        .not.toHaveProperty("remoteMessage");
    },
  );

  it.each(["credential_overlay_wrong_type", "credential_overlay_wrong_target"])(
    "names the backend-reported or explicitly requested account, alternative and safe commands on %s refusal (#5218)",
    async (code) => {
      const remote = {
        ...profile(),
        id: "remote-box",
        transport: { kind: "ssh" },
        expected: {
          ...profile().expected,
          capabilities: ["agent_spawn.start.v1", "agent_spawn.account_choice.v3"],
        },
      };
      const blockedMessage = `${code}: the account folder has its own plugins and sessions where Dure ` +
        "links the shared ones from the provider's home; leave them intact; use another account or add a new one";
      const preview = async ({
        backendProfile = remote,
        message = blockedMessage,
        accountId,
        alternative,
        explicitAccount = false,
      } = {}) =>
        collectAgentSpawnQuery({
          action: "preview",
          newAgent: true,
          projectId: "demo-project",
          providerId: "codex",
          agentName: "demo",
          worktree: { kind: "project_root" },
          prompt: "Fix it",
          idempotencyKey: "spawn-request-1",
          executionProfile: {
            kind: "credential_reference",
            reference_id: "codex-work",
            credential_generation: "gen-work",
          },
          explicitAccount,
          accountChoice: explicitAccount ? "fixed" : "automatic",
          backend: { profile: backendProfile },
          requestBackend: async () => {
            throw new BackendTransportError("backend_transport_remote_error", {
              details: remoteRefusalDetails(backendProfile, {
                code,
                message,
                details: {
                  disposition: "terminal",
                  ...(accountId ? { accountId } : {}),
                  ...(alternative ? { alternative } : {}),
                },
              }),
            });
          },
        });

      // 1. When the backend names the refused account (`details.accountId`),
      // the CLI names that account and never blames the request's account —
      // even when the request named `codex-work` (A) and a prior plan chose
      // `codex-home` (B).
      const planOnB = await preview({ accountId: "codex-home", alternative: "codex-backup" });
      expect(planOnB.error).toMatchObject({
        remoteCode: code,
        accountId: "codex-home",
        alternative: "codex-backup",
      });
      const textPlanOnB = formatAgentSpawnQuery(planOnB);
      expect(textPlanOnB).toContain("Account codex-home cannot be used. The account folder has its own plugins and sessions");
      expect(textPlanOnB).toContain("Use another account: start a new Run with --account codex-backup");
      expect(textPlanOnB).toContain("Sign in separately: dure accounts add codex --backend remote-box --name <new-name>");
      expect(textPlanOnB).toContain("dure accounts forget codex --account codex-home --backend remote-box");
      expect(textPlanOnB).not.toContain("codex-work");

      // 2. When an older backend omits `details.accountId` and the caller did
      // not pass `--account`, the CLI must not blame the request's account or
      // offer `accounts forget`; it points to `dure accounts list`.
      const olderUnpinned = await preview();
      expect(olderUnpinned.error.remoteCode).toBe(code);
      expect(olderUnpinned.error.accountId).toBeUndefined();
      const textOlderUnpinned = formatAgentSpawnQuery(olderUnpinned);
      expect(textOlderUnpinned).toContain("The account folder has its own plugins and sessions");
      expect(textOlderUnpinned).toContain(
        "List accounts: dure accounts list codex --backend remote-box, then start a new Run with --account <other-account>",
      );
      expect(textOlderUnpinned).toContain("Sign in separately: dure accounts add codex --backend remote-box --name <new-name>");
      expect(textOlderUnpinned).not.toContain("codex-work");
      expect(textOlderUnpinned).not.toContain("accounts forget");

      // 3. When the caller explicitly passed `--account`, an older backend
      // omitting `details.accountId` still names the requested account.
      const local = {
        ...remote,
        id: "local",
        transport: { kind: "local" },
      };
      const explicitLocal = await preview({
        backendProfile: local,
        message: `${code}: private locator`,
        explicitAccount: true,
      });
      expect(explicitLocal.error).toMatchObject({ remoteCode: code, accountId: "codex-work" });
      expect(explicitLocal.error.alternative).toBeUndefined();
      const textExplicitLocal = formatAgentSpawnQuery(explicitLocal);
      expect(textExplicitLocal).toContain("Account codex-work cannot be used.");
      expect(textExplicitLocal).toContain("List accounts: dure accounts list codex, then start a new Run with --account <other-account>");
      expect(textExplicitLocal).toContain("Sign in separately: dure accounts add codex --name <new-name>");
      expect(textExplicitLocal).toContain("dure accounts forget codex --account codex-work");
      expect(textExplicitLocal).not.toContain("--backend local");
      expect(JSON.stringify(explicitLocal)).not.toContain("private locator");

      // Legacy <= v0.3.90 wording and truncated `and N more` lists still render
      // with the safe guidance.
      const legacy = await preview({
        accountId: "codex-work",
        message: `${code}: the account folder has its own plugins, sessions and 3 more where Dure ` +
          "links the shared ones from the provider's home; move them out of the folder and try again",
      });
      expect(formatAgentSpawnQuery(legacy)).toContain(
        "Account codex-work cannot be used. The account folder has its own plugins, sessions and 3 more",
      );

      // 4. End-to-end `collectAgentRun`: request selects `codex-work` (A)
      // without `--account`; preview plans on `codex-home` (B), and apply
      // fails on `codex-home` with `details.accountId == "codex-home"`.
      const workProfile = { kind: "credential_reference", reference_id: "codex-work", credential_generation: "gen-work" };
      const homeProfile = { kind: "credential_reference", reference_id: "codex-home", credential_generation: "gen-home" };
      const runPlanOnB = await collectAgentRun({
        ...request({ providerId: "codex", executionProfile: workProfile }),
        prompt,
        newAgent: true,
        appSelected: true,
        explicitAccount: false,
        warn: () => {},
        backend: { profile: remote },
        requestBackend: async (_, { operation, body }) => {
          if (operation === "agent_spawn.start" && body.prepareOnly === true) {
            const plannedReceipt = canonicalNativeReceipt();
            plannedReceipt.plan.request.agentNameSupplied = true;
            plannedReceipt.plan.request.providerId = "codex";
            plannedReceipt.plan.request.executionProfile = homeProfile;
            return backendResult({
              schemaVersion: 1,
              receipt: plannedReceipt,
              place: { kind: "project", path: "/workspace/demo" },
              conversation: null,
              accountNotice: { reason: "first", leftPercent: 80 },
            });
          }
          throw new BackendTransportError("backend_transport_remote_error", {
            details: remoteRefusalDetails(remote, {
              code,
              message: blockedMessage,
              details: { disposition: "terminal", accountId: "codex-home" },
            }),
          });
        },
      });
      expect(runPlanOnB.report.action).toBe("apply");
      expect(runPlanOnB.report.error.accountId).toBe("codex-home");
      const textRunPlanOnB = formatAgentRun(runPlanOnB.report);
      expect(textRunPlanOnB).toContain("Account codex-home cannot be used.");
      expect(textRunPlanOnB).toContain("dure accounts forget codex --account codex-home --backend remote-box");
      expect(textRunPlanOnB).not.toContain("codex-work");

      // `--no-recovery` without `--account` on an older backend omitting
      // `details.accountId` also does not blame the request's account.
      const runNoRecoveryOlder = await collectAgentRun({
        ...request({ providerId: "codex", executionProfile: workProfile }),
        prompt,
        newAgent: true,
        appSelected: true,
        explicitAccount: false,
        noRecovery: true,
        warn: () => {},
        backend: {
          profile: {
            ...remote,
            expected: {
              ...remote.expected,
              capabilities: [...remote.expected.capabilities, "account_recovery.boundary.v1"],
            },
          },
        },
        requestBackend: async () => {
          throw new BackendTransportError("backend_transport_remote_error", {
            details: remoteRefusalDetails(remote, {
              code,
              message: blockedMessage,
              details: { disposition: "terminal" },
            }),
          });
        },
      });
      expect(runNoRecoveryOlder.report.error.accountId).toBeUndefined();
      const textNoRecoveryOlder = formatAgentRun(runNoRecoveryOlder.report);
      expect(textNoRecoveryOlder).not.toContain("codex-work");
      expect(textNoRecoveryOlder).not.toContain("accounts forget");
      expect(textNoRecoveryOlder).toContain("dure accounts list codex --backend remote-box");

      // Unreviewed error objects carrying `accountId` never bypass sanitization
      // in `formatAgentSpawnQuery` / `spawnUnavailableText`.
      const unreviewed = formatAgentSpawnQuery({
        kind: "dure.agent_spawn.error",
        error: { remoteCode: code, accountId: "codex-work", message: `${code}: /Users/secret/path` },
      });
      expect(unreviewed).not.toContain("/Users/secret/path");
      expect(unreviewed).toContain("dure accounts add PROVIDER --name NEW_NAME");

      // Direct callers of `accountRefusal` validate `accountId` and `alternative`
      // and fall back to `register` for providers without backend sign-in.
      const invalidIds = accountRefusal(code, blockedMessage, {
        accountId: "../bad",
        providerId: "codex",
        backendId: "remote-box",
        alternative: "bad id; rm -rf",
      });
      expect(invalidIds).not.toHaveProperty("accountId");
      expect(invalidIds.message).not.toContain("../bad");
      expect(invalidIds.message).not.toContain("rm -rf");
      expect(invalidIds.message).not.toContain("accounts forget");
      expect(invalidIds.message).toContain("dure accounts list codex --backend remote-box");

      const invalidAlt = accountRefusal(code, blockedMessage, {
        accountId: "codex-work",
        providerId: "kimi",
        backendId: "remote-box",
        alternative: "bad id; rm -rf",
      });
      expect(invalidAlt.accountId).toBe("codex-work");
      expect(invalidAlt.message).not.toContain("rm -rf");
      expect(invalidAlt.message).toContain("dure accounts list kimi --backend remote-box");
      expect(invalidAlt.message).toContain("dure accounts register kimi --backend remote-box --dir kimi-<new-name>");
    },
  );

  describe("dure run prints the lines dure spawn does, each ID short (#2924)", () => {
    const applied = (value) => ({ kind: "dure.agent_spawn.apply", action: "apply", found: true, receipt: value });

    it("only calls the local project containing the caller its own checkout", () => {
      const value = succeededNativeReceipt();
      const path = process.cwd();
      const local = { ...applied(value), source: { transport: "local" }, place: { kind: "project", path } };
      expect(formatAgentRun(local)).not.toContain("your checkout");
      value.plan.request.worktree = { kind: "cloud" };
      expect(formatAgentRun(local)).not.toContain("your checkout");
      value.plan.request.worktree = { kind: "project_root" };
      expect(formatAgentRun({ ...local, source: { transport: "ssh" } })).not.toContain("your checkout");
      expect(formatAgentRun({ ...local, place: { kind: "project", path: path + "-other" } })).not.toContain("your checkout");
      expect(formatAgentRun(local)).toContain(`Works in your checkout, ${path}. For its own: --worktree.`);
    });

    it("points to terminal approvals for a run without a pane", () => {
      const value = succeededNativeReceipt();
      const message = "Oh My Pi shows its questions only in its terminal.";
      value.plan.request.providerId = "oh-my-pi";
      for (const state of ["background", "headless"]) {
        const output = formatAgentRun(applied(value), { presentation: { state } });
        expect(output).toContain(message);
        expect(output).toContain("A version before 15.5, or one started by an older Dure, runs commands without asking.");
      }
      value.plan.request.permissionMode = "skip_permissions";
      expect(formatAgentRun(applied(value), { presentation: { state: "background" } })).not.toContain(message);
      value.plan.request.permissionMode = "default";
      const presentation = { state: "opened", pane: { spaceId: "s", panelId: "p" } };
      expect(formatAgentRun(applied(value), { presentation })).not.toContain(message);
      value.plan.request.providerId = "cline";
      expect(formatAgentRun(applied(value), { presentation: { state: "background" } })).not.toContain("only in its terminal");
    });

    it("keeps every line in its place, the Session by its short ID and the operation whole for --operation-id", () => {
      const value = succeededNativeReceipt();
      expect([value.operationId, value.plan.agentId, value.plan.launch.sessionId]).toEqual([
        "spawn-0123456789abcdef0123456789abcdef", "agent-0123456789abcdef0123456789abcdef",
        "session-0123456789abcdef0123456789abcdef"]);
      const presentation = { state: "opened", pane: { spaceId: "space-1", panelId: "panel-1" } };
      const whole = formatAgentSpawnQuery(applied(value)).split("\n");
      expect(formatAgentRun(applied(value), { presentation,
        registration: { state: "failed", error: { code: "client_unreachable" } } }).split("\n")).toEqual([
        `operation\t${value.operationId}`, `plan\t${value.plan.planToken}`, "state\tsucceeded", "agent\tcodex-1",
        "account\tprovider_default", "permission\tdefault (backend_fallback)", "session\t01234567", "pane\tspace-1/panel-1",
        "registration\tfailed (client_unreachable); inspect with dure runs show 01234567",
      ]);
      // dure spawn's next step takes the whole operation ID and plan token.
      expect(whole).toEqual([`operation\t${value.operationId}`, `plan\t${value.plan.planToken}`, "state\tsucceeded",
        "agent\tcodex-1", "account\tprovider_default", "permission\tdefault (backend_fallback)", `session\t${value.plan.launch.sessionId}`]);
    });

    it("includes --backend and dure runs open when remote background registration fails (#5008)", () => {
      const value = succeededNativeReceipt();
      const remoteReport = { ...applied(value), source: { profileId: "build-box" } };
      const lines = formatAgentRun(remoteReport, {
        presentation: { state: "headless", reason: "agent_caller" },
        registration: { state: "failed", error: { code: "client_backend_host_unmapped" } },
      }).split("\n");
      expect(lines).toContain(
        "registration\tfailed (client_backend_host_unmapped); inspect with dure runs show 01234567 --backend build-box, " +
        "or open with dure runs open 01234567 --backend build-box --space <space-id>",
      );
      // When pane presentation already failed with its own open command, avoid duplicating it.
      const failedPaneLines = formatAgentRun(remoteReport, {
        presentation: { state: "failed", error: { code: "client_space_not_found", message: "Open its pane with dure runs open 01234567 --backend build-box --space s." } },
        registration: { state: "failed", error: { code: "client_backend_host_unmapped" } },
      }).split("\n");
      expect(failedPaneLines).toContain(
        "registration\tfailed (client_backend_host_unmapped); inspect with dure runs show 01234567 --backend build-box",
      );
    });

    it("names a Session and a parent that have other random parts, short", () => {
      const value = succeededNativeReceipt();
      value.plan.launch.sessionId = "runtime-native-4ab3cdef0000000000000000000000ff";
      value.plan.request.parent = { sessionId: "session-1ead00000000000000000000000000ff", workspaceId: "workspace-1" };
      const text = formatAgentRun(applied(value)).split("\n");
      expect(text).toContain("parent\t1ead0000");
      expect(text).toContain("session\t4ab3cdef");
    });
  });

  describe("a chat Run whose Codex login is not usable", () => {
    const stopped = async (value) => collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () => backendResult({ schemaVersion: 1, receipt: value }),
    });
    const said = (report) => {
      const text = formatAgentRun(report);
      const [rows, guidance] = text.split("error\tcodex_app_server_credential_unavailable\n");
      expect(rows).toContain("state\tretry_required");
      return guidance;
    };

    it("says it used the default login, and how to start on another account or keep the Run", async () => {
      const report = await stopped(loginRefusedStructuredReceipt());
      expect(said(report)).toBe(
        "codex's default login isn't signed in on backend remote-a, or its sign-in expired. A Run uses that " +
          "login unless --account or the app selects another one.\n" +
          "To start on another account, run the command again with --account ACCOUNT, a new --idempotency-key " +
          "and, because this Run made the branch agent/codex-1, another --worktree name " +
          "(or --branch, if you named the branch). " +
          "dure accounts list codex --backend remote-a shows the accounts.\n" +
          "To keep this Run, sign in on that host with dure accounts login codex --device-auth " +
          "(or codex login --device-auth on an older host without that command), then run the same command with " +
          "--idempotency-key spawn-request-1.",
      );
      expect(runReceiptSummary(report).error).toEqual({
        stage: "structured_launch",
        code: "codex_app_server_credential_unavailable",
        detail: null,
        message: said(report),
      });
    });

    it("asks for no new worktree name when the Run made none", async () => {
      const value = loginRefusedStructuredReceipt();
      value.plan.request.worktree = { kind: "project_root" };
      const guidance = formatAgentRun({ ...(await stopped(loginRefusedStructuredReceipt())), receipt: value });
      expect(guidance).toContain("with --account ACCOUNT and a new --idempotency-key. dure accounts list");
      expect(guidance).not.toContain("--worktree");
    });

    it("names a registered account, and where its sign-in commands are", async () => {
      const guidance = said(await stopped(loginRefusedStructuredReceipt(request(), {
        kind: "credential_reference", reference_id: "codex-work", credential_generation: "generation-1",
      })));
      expect(guidance).toContain("codex account codex-work isn't signed in on backend remote-a, or its sign-in expired.\n");
      expect(guidance).toContain("To keep this Run, sign that account in again (see dure accounts help), " +
        "then run the same command with --idempotency-key spawn-request-1.");
      expect(guidance).not.toContain("default login");
      expect(guidance).not.toContain("codex login");
    });

    it("leaves the advice out of dure spawn, whose commands do not take it", async () => {
      const report = await stopped(loginRefusedStructuredReceipt());
      expect(formatAgentSpawnQuery(report).endsWith("error\tcodex_app_server_credential_unavailable")).toBe(true);
    });

    it("adds nothing to a Run that stopped for another reason", async () => {
      const value = loginRefusedStructuredReceipt();
      value.recovery.error_code = "codex_app_server_launch_failed";
      const report = await stopped(value);
      expect(formatAgentRun(report).endsWith("error\tcodex_app_server_launch_failed")).toBe(true);
      expect(runReceiptSummary(report).error.message).toBeNull();
    });
  });

  describe("a terminal Run stopped at a first-run question only a person answers (#3181)", () => {
    const stopped = async (value) => collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () => backendResult({ schemaVersion: 1, receipt: value }),
    });
    const guidance = (report, presentation) => {
      const text = formatAgentRun(report, { presentation }).split("\n");
      const advice = text.slice(text.findIndex((line) => line.startsWith("detail\t")) + 1, -1);
      // --json carries the same advice in summary.error.message.
      expect(runReceiptSummary(report, presentation).error.message).toBe(advice.join("\n"));
      return advice;
    };
    const headless = { state: "headless", reason: "no_client" };
    const applied = (value) => ({ kind: "dure.agent_spawn.apply", receipt: value, source: { profileId: "local" } });

    it("says how to show the person the waiting terminal, and that the task goes on by itself", async () => {
      const value = trustGatedNativeReceipt();
      expect(guidance(await stopped(value), headless)).toEqual([
        "The agent was started, but was not working yet. Dure didn't ask the person about this folder, so the agent asks in its own terminal, " +
          "and only they decide that. Show it to them with " +
          `dure runs open ${value.plan.agentId} --space SPACE --backend remote-a in the app.`,
        "Once they're past it, the agent starts on the task by itself: do not send the task again.",
      ]);
      // A brief the Host holds behind the question goes on the same way.
      value.completed[1].evidence.startup_gate.launch_prompt_carried = false;
      expect(guidance(await stopped(value), headless)[1]).toBe(
        "Once they're past it, the agent starts on the task by itself: do not send the task again.");
    });

    it("needs no command when the agent's pane is open in the app", async () => {
      const opened = { state: "opened", pane: { spaceId: "space-1", panelId: "panel-1" } };
      const [where] = guidance(await stopped(loginGatedNativeReceipt()), opened);
      expect(where).toBe("The agent was started, but was not working yet. The agent's account is not signed in, and only a person signs it in. " +
        "Its pane is open in the app.");
    });

    it("names the gate the delivery stopped at, not one the person answered before it", async () => {
      // The folder was trusted while the Host held the brief, then Claude ended
      // that turn at sign-in: the backend's detail says to send it again.
      const value = trustGatedNativeReceipt();
      value.completed[1].evidence.startup_gate.launch_prompt_carried = false;
      value.recovery.error_code = "agent_spawn_prompt_behind_login";
      value.recovery.error_detail = "Claude Code ended its first turn at sign-in because the selected account's login " +
        "is missing or expired; nothing ran and Claude does not retry that turn, so sign in again with /login in the " +
        "session, then send the prompt again";
      expect(guidance(await stopped(value), headless).map((line) => line.split(". Show")[0])).toEqual([
        "The agent was started, but was not working yet. The agent's account is not signed in, and only a person signs it in",
        "The detail says what becomes of the task once they're past it.",
      ]);
      // A prompt that went in after the question and was not taken up, and a
      // delivery that recorded no failure yet, stop at no question.
      const unanswered = trustGatedNativeReceipt();
      unanswered.recovery.error_code = "agent_spawn_prompt_unanswered";
      const inFlight = trustGatedNativeReceipt();
      delete inFlight.recovery.error_code;
      delete inFlight.recovery.error_detail;
      for (const receipt of [unanswered, inFlight]) {
        expect(formatAgentRun(applied(receipt), { presentation: headless })).not.toContain("only a person");
        expect(runReceiptSummary(applied(receipt), headless).error?.message ?? null).toBeNull();
      }
    });

    it("says to run the command again when nothing was typed in", async () => {
      const value = trustGatedNativeReceipt();
      value.completed[1].evidence.startup_gate.launch_prompt_carried = false;
      value.state = "retry_required";
      value.recovery = { kind: "retry_required", stage: "prompt_delivery", failed_attempt: 1,
        error_code: "agent_spawn_prompt_behind_workspace_trust", error_detail: "Claude Code is asking whether to trust " +
          "this folder before it reads anything; typing the prompt now would answer that dialog instead, so trust the " +
          "folder in the session and retry", inputs: value.recovery.inputs };
      expect(guidance(await stopped(value), headless)[1]).toBe("Nothing was typed into it: once they're past it, run " +
        `the same command again with --idempotency-key ${value.plan.request.idempotencyKey}, which sends the task.`);
    });

    it("says only the person can trust the folder a Run waits for, and that it goes on by itself", () => {
      const value = trustGatedNativeReceipt();
      value.completed.pop();
      value.state = "retry_required";
      value.recovery = { kind: "retry_required", stage: "runtime_launch", failed_attempt: 1,
        error_code: "agent_spawn_waiting_for_folder_trust",
        error_detail: "waiting for the person to answer in Dure whether to trust /work/cedar" };
      const { message, detail } = runReceiptSummary(applied(value), headless).error;
      expect(detail).toContain("/work/cedar");
      expect(message).toMatch(/only they can answer\. They answer in .* or on the phone paired with that computer\. Once they trust it, the agent starts by itself\. .*Do not run the command again\./u);
      expect(message).toContain(`runs show ${value.plan.agentId}`);
      expect(formatAgentRun(applied(value), { presentation: headless })).toContain(message);
    });

    it("names the folder the person chose not to trust", () => {
      const value = trustGatedNativeReceipt();
      value.state = "failed";
      value.recovery = { kind: "none" };
      value.terminalCode = "agent_spawn_folder_not_trusted";
      value.checkoutRegistration = { instance: { canonicalPath: "/work/cedar" } };
      expect(runReceiptSummary(applied(value), headless).error.message)
        .toBe("The agent did not start, because the person chose not to trust /work/cedar. " +
          "Starting an agent there again asks them again.");
      delete value.checkoutRegistration;
      expect(runReceiptSummary(applied(value), headless).error.message).toContain("not to trust its folder.");
    });

    it("names a late first setup without adding a launch gate or replaying the prompt", async () => {
      const value = trustGatedNativeReceipt();
      delete value.completed[1].evidence.startup_gate;
      value.completed[1].inputs.provider_id = "antigravity";
      value.completed[1].evidence.session.providerId = "antigravity";
      value.plan.request.providerId = "antigravity";
      value.plan.request.executionProfile = { kind: "credential_reference", reference_id: "work", credential_generation: "g" };
      value.recovery.error_code = "antigravity_first_setup_open";
      value.recovery.error_detail = "Antigravity's first setup is still open for Work login. Answer its questions in the agent's terminal. The prompt was sent with the launch command and must not be sent again.";
      const report = await stopped(value);
      expect(agentRunExitCode({ ...report, action: "apply" })).toBe(4);
      const text = formatAgentRun(report, { presentation: headless });
      expect(text).toContain("Antigravity's first setup is still open for Work login.");
      expect(text).toContain("do not send the task again");
      expect(text).not.toContain("trust this folder");
    });

    it("leaves what becomes of the task to the detail for a question only the delivery names", async () => {
      const value = trustGatedNativeReceipt();
      delete value.completed[1].evidence.startup_gate;
      value.recovery.error_code = "agent_spawn_prompt_behind_hook_review";
      const [where, task] = guidance(await stopped(value), headless);
      expect(where).toMatch(/^The agent was started, but was not working yet\. The agent is asking about hooks that are new or changed, and only a person decides that\. /u);
      expect(task).toBe("The detail says what becomes of the task once they're past it.");
    });

    it("adds nothing to dure spawn, to a Run past its question, or to one that stopped for another reason", async () => {
      expect(formatAgentSpawnQuery(await stopped(trustGatedNativeReceipt()))).not.toContain("dure attach");
      const answered = succeededNativeReceipt();
      answered.completed[1].evidence.startup_gate = { kind: "workspace_trust", launch_prompt_carried: false };
      expect(formatAgentRun(applied(answered))).not.toContain("only a person");
      const failed = trustGatedNativeReceipt();
      failed.state = "failed";
      failed.recovery = { kind: "none" };
      failed.terminalCode = "agent_spawn_runtime_launch_failed";
      expect(runReceiptSummary(applied(failed)).error).toMatchObject({ code: "agent_spawn_runtime_launch_failed", message: null });
    });
  });

  it("presents a completed structured Run through the provider-neutral client route", async () => {
    const requests = [];
    const value = succeededStructuredReceipt();
    const presentation = await presentAgentRunRuntime({
      report: {
        kind: "dure.agent_spawn.apply",
        receipt: value,
      },
      target: {
        state: "requested",
        reason: "explicit_space",
        spaceId: "space-a",
        windowLabel: "main",
      },
      profile: profile(),
      projectPath: "/remote/dure",
      descriptor: {
        port: 42,
        token: "client-control-token",
        channel: "stable",
        generation: "client-generation-1",
        buildId: "0.1.4+fixture",
      },
      fetchImpl: async (url, init) => {
        requests.push({ url, body: JSON.parse(init.body) });
        return new Response(
          JSON.stringify({
            ok: true,
            pane: {
              spaceId: "space-a",
              desktopId: "space-a",
              panelId: `agent:${value.plan.agentId}`,
              agentId: value.plan.agentId,
              interactionSessionId: "interaction-session-1",
              interactionProfile: "structured_protocol",
              outcome: "created",
            },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      },
    });

    expect(presentation).toMatchObject({
      state: "opened",
      pane: {
        spaceId: "space-a",
        panelId: `agent:${value.plan.agentId}`,
        interactionSessionId: "interaction-session-1",
        interactionProfile: "structured_protocol",
      },
    });
    expect(requests).toEqual([
      {
        url: "http://127.0.0.1:42/agent/present",
        body: expect.objectContaining({
          schemaVersion: 1,
          interactionProfile: "structured_protocol",
          backendProfileId: "remote-a",
          source: "ssh",
          hostId: "remote-a",
          remote: {
            host: "dev.example.test",
            port: 2222,
            user: "dev",
          },
          agentId: value.plan.agentId,
          interactionSessionId: "interaction-session-1",
          projectPath: "/remote/dure",
          spaceId: "space-a",
          windowLabel: "main",
        }),
      },
    ]);
  });

  it("accepts the managed launch prompt receipt without exposing plaintext", async () => {
    const value = succeededNativeReceipt({ initialPromptAccepted: true });
    const report = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () =>
        backendResult({ schemaVersion: 1, receipt: value }),
    });

    expect(report).toMatchObject({
      kind: "dure.agent_spawn.status",
      receipt: {
        state: "succeeded",
        completed: [
          expect.anything(),
          {
            evidence: {
              stage: "runtime_launch",
              initial_prompt_accepted: true,
            },
          },
          expect.anything(),
        ],
      },
    });
    expect(JSON.stringify(report)).not.toContain(prompt);
  });

  it("keeps a prompt queued behind Claude's trust prompt out of the accepted evidence", async () => {
    const status = (receipt) => collectAgentSpawnQuery({
      action: "status",
      operationId: receipt.operationId,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () =>
        backendResult({ schemaVersion: 1, receipt }),
    });

    const report = await status(trustGatedNativeReceipt());
    expect(report.kind).toBe("dure.agent_spawn.status");
    expect(report.receipt.state).toBe("prompt_delivery_uncertain");
    expect(report.receipt.completed[1].evidence).toMatchObject({
      stage: "runtime_launch",
      startup_gate: { kind: "workspace_trust", launch_prompt_carried: true },
    });
    expect(report.receipt.completed[1].evidence.initial_prompt_accepted).toBeUndefined();
    const text = formatAgentSpawnQuery(report);
    expect(text).toContain("state\tprompt_delivery_uncertain");
    expect(text).toContain("startup_gate\tworkspace_trust");
    expect(text).toContain("error\tagent_spawn_prompt_behind_workspace_trust");
    expect(text).toContain("detail\tClaude Code is asking");
    expect(text).not.toContain("undefined");

    // A receipt that claims the launch prompt was accepted behind the gate
    // contradicts itself and is not a receipt.
    const contradictory = trustGatedNativeReceipt();
    contradictory.completed[1].evidence.initial_prompt_accepted = true;
    expect((await status(contradictory)).kind).toBe("dure.agent_spawn.error");

    // A gate a newer backend knows doesn't cost the whole receipt (#2613).
    const unknownGate = trustGatedNativeReceipt();
    unknownGate.completed[1].evidence.startup_gate.kind = "something_else";
    const unknown = await status(unknownGate);
    expect(unknown.kind).toBe("dure.agent_spawn.status");
    expect(recordedStartupGate(unknownGate)).toBeNull();
    expect(formatAgentSpawnQuery(unknown)).toContain("startup_gate\tsomething_else");
    unknownGate.completed[1].evidence.startup_gate.kind = "not a gate";
    expect((await status(unknownGate)).kind).toBe("dure.agent_spawn.error");

    // Codex's question about its hooks is named by the delivery it stopped.
    const hookReview = trustGatedNativeReceipt();
    delete hookReview.completed[1].evidence.startup_gate;
    hookReview.recovery.error_code = "agent_spawn_prompt_behind_hook_review";
    expect(formatAgentSpawnQuery(await status(hookReview))).toContain("error\tagent_spawn_prompt_behind_hook_review");
    expect(stoppedAtStartupGate(hookReview)).toBe("hook_review");

    // Claude's one-time Code Mode question is a gate of its own (#2158).
    const codeMode = trustGatedNativeReceipt();
    codeMode.completed[1].evidence.startup_gate.kind = "code_mode";
    codeMode.recovery.error_code = "agent_spawn_prompt_behind_code_mode";
    const codeModeText = formatAgentSpawnQuery(await status(codeMode));
    expect(codeModeText).toContain("startup_gate\tcode_mode");
    expect(codeModeText).toContain("error\tagent_spawn_prompt_behind_code_mode");
  });

  it("keeps a prompt queued behind Codex's sign-in screen out of the accepted evidence", async () => {
    const receipt = loginGatedNativeReceipt();
    const report = await collectAgentSpawnQuery({
      action: "status",
      operationId: receipt.operationId,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () =>
        backendResult({ schemaVersion: 1, receipt }),
    });

    expect(report.kind).toBe("dure.agent_spawn.status");
    expect(report.receipt.state).toBe("prompt_delivery_uncertain");
    expect(report.receipt.recovery.kind).toBe("do_not_replay_prompt");
    expect(report.receipt.completed[1].evidence).toMatchObject({
      stage: "runtime_launch",
      startup_gate: { kind: "login", launch_prompt_carried: true },
    });
    const text = formatAgentSpawnQuery(report);
    expect(text).toContain("startup_gate\tlogin");
    expect(text).toContain("error\tagent_spawn_prompt_behind_login");
    expect(text).toContain("detail\tCodex is showing its sign-in screen");
  });

  it("projects one advanced native Session with the matching effective create key", async () => {
    const value = succeededNativeReceipt({
      sessionId: "session-successor",
      launchIdempotencyKey: "spawn-runtime:successor",
    });
    const report = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () =>
        backendResult({ schemaVersion: 1, receipt: value }),
    });
    expect(report).toMatchObject({
      kind: "dure.agent_spawn.status",
      receipt: { state: "succeeded" },
    });

    const requests = [];
    await presentAgentRunRuntime({
      report: { kind: "dure.agent_spawn.apply", receipt: value },
      target: {
        state: "requested",
        reason: "explicit_space",
        spaceId: "space-a",
        windowLabel: "main",
      },
      profile: profile(),
      projectPath: "/remote/dure",
      descriptor: {
        port: 42,
        token: "client-control-token",
        channel: "stable",
        generation: "client-generation-1",
        buildId: "0.1.4+fixture",
      },
      fetchImpl: async (_url, init) => {
        requests.push(JSON.parse(init.body));
        return new Response(JSON.stringify({
          ok: true,
          pane: {
            spaceId: "space-a",
            desktopId: "space-a",
            panelId: `agent:${value.plan.agentId}`,
            agentId: value.plan.agentId,
            sessionId: "session-successor",
            workspaceId: value.plan.workspaceId,
            runtime: "hmux_managed_v1",
            outcome: "created",
          },
        }), { status: 200, headers: { "Content-Type": "application/json" } });
      },
    });
    expect(requests[0]).toMatchObject({
      sessionId: "session-successor",
      preparedSessionId: value.plan.launch.sessionId,
      launchIdempotencyKey: "spawn-runtime:successor",
    });
  });

  it.each([undefined, "native_cli"])("presents native preference %s to v1 apps", async (interactionPreference) => {
    const value = succeededNativeReceipt();
    if (interactionPreference) {
      value.plan.request.interactionPreference = interactionPreference;
    }
    const requests = [];
    await presentAgentRunRuntime({
      report: { kind: "dure.agent_spawn.apply", receipt: value },
      target: {
        state: "requested",
        reason: "explicit_space",
        spaceId: "space-a",
        windowLabel: "main",
      },
      profile: profile(),
      descriptor: {
        port: 42,
        token: "client-control-token",
        channel: "stable",
        generation: "client-generation-1",
        buildId: "0.1.4+fixture",
      },
      fetchImpl: async (_url, init) => {
        requests.push(JSON.parse(init.body));
        return new Response(JSON.stringify({
          ok: true,
          pane: {
            spaceId: "space-a",
            desktopId: "space-a",
            panelId: `agent:${value.plan.agentId}`,
            agentId: value.plan.agentId,
            sessionId: value.plan.launch.sessionId,
            workspaceId: value.plan.workspaceId,
            runtime: "hmux_managed_v1",
            outcome: "created",
          },
        }), { status: 200, headers: { "Content-Type": "application/json" } });
      },
    });

    expect(requests[0]).toMatchObject({
      sessionId: value.plan.launch.sessionId,
    });
    expect(requests[0]).not.toHaveProperty("preparedSessionId");
    expect(requests[0]).not.toHaveProperty("launchIdempotencyKey");
  });

  it("rejects mixed or missing successor create identity", async () => {
    for (const value of [
      succeededNativeReceipt({
        sessionId: "session-successor",
        launchIdempotencyKey: "spawn-runtime:spawn-0123456789abcdef0123456789abcdef",
      }),
      succeededNativeReceipt({
        sessionId: "session-successor",
        omitLaunchIdempotencyKey: true,
      }),
      succeededNativeReceipt({
        launchIdempotencyKey: "spawn-runtime:successor",
      }),
    ]) {
      const report = await collectAgentSpawnQuery({
        action: "status",
        operationId: value.operationId,
        backend: { profile: profile(), transportOptions: {} },
        requestBackend: async () =>
          backendResult({ schemaVersion: 1, receipt: value }),
      });
      expect(report).toMatchObject({
        kind: "dure.agent_spawn.error",
        error: { code: "backend_agent_spawn_payload_invalid" },
      });
    }
  });

  it("hashes prompt plaintext locally and returns one strict durable preview", async () => {
    const calls = [];
    const report = await collectAgentSpawnQuery({
      action: "preview",
      projectId: "dure",
      providerId: "codex",
      agentName: "codex-1",
      worktree: worktree(),
      idempotencyKey: "spawn-request-1",
      prompt,
      backend: { profile: profile(), transportOptions: { marker: true } },
      requestBackend: async (_profile, backendRequest, options) => {
        calls.push({ backendRequest, options });
        return backendResult({ schemaVersion: 1, receipt: receipt(backendRequest.body) });
      },
    });

    expect(report).toMatchObject({
      kind: "dure.agent_spawn.preview",
      complete: true,
      found: true,
      source: {
        appDaemonRequired: false,
        profileId: "remote-a",
        transport: "ssh",
      },
      receipt: { operationId: "spawn-0123456789abcdef0123456789abcdef" },
    });
    expect(calls[0]).toMatchObject({
      backendRequest: {
        operation: "agent_spawn.preview",
        requiredCapabilities: ["agent_spawn.preview.v2"],
        body: request(),
      },
      options: { deadlineMs: 15_000, maxResponseBytes: 262_144, marker: true },
    });
    expect(JSON.stringify(calls)).not.toContain(prompt);
    expect(JSON.stringify(report)).not.toContain(prompt);
    expect(agentSpawnQueryExitCode(report)).toBe(0);
    expect(formatAgentSpawnQuery(report)).toContain("state\tapplying");
  });

  it("records an inbox-only send delivery on a terminal Run and reports it", async () => {
    const calls = [];
    const options = {
      action: "preview",
      projectId: "dure",
      providerId: "codex",
      agentName: "codex-1",
      worktree: worktree(),
      idempotencyKey: "spawn-request-1",
      prompt,
      interactionPreference: "native_cli",
      sendDelivery: "inbox",
      backend: { profile: profile() },
      requestBackend: async (_profile, backendRequest) => {
        calls.push(backendRequest);
        return backendResult({ schemaVersion: 1, receipt: receipt(backendRequest.body) });
      },
    };
    const report = await collectAgentSpawnQuery(options);

    expect(calls[0].body).toMatchObject({ sendDelivery: "inbox", interactionPreference: "native_cli" });
    expect(calls[0].requiredCapabilities).toContain("agent_spawn.send_delivery.v1");
    expect(report.receipt.plan.request.sendDelivery).toBe("inbox");
    expect(formatAgentSpawnQuery(report)).toContain("send_delivery\tinbox");
    expect(runReceiptSummary(report).sendDelivery).toBe("inbox");
    expect(runReceiptSummary({ receipt: receipt() }).sendDelivery).toBeNull();

    // An inbox lives in a terminal Session, and only known deliveries exist.
    for (const overrides of [{ interactionPreference: undefined }, { sendDelivery: "terminal" }]) {
      expect((await collectAgentSpawnQuery({ ...options, ...overrides })).error.code)
        .toBe("agent_spawn_request_invalid");
    }
    expect(calls).toHaveLength(1);
  });

  it("sends New a name in plain words, and takes the handle its backend made of it", async () => {
    const calls = [];
    const starting = profile();
    starting.expected.capabilities.push("agent_spawn.start.v1");
    const ask = (agentName, handle) => collectAgentSpawnQuery({
      action: "preview",
      newAgent: true,
      projectId: "dure",
      providerId: "codex",
      agentName,
      agentNameSupplied: true,
      worktree: worktree(),
      idempotencyKey: "spawn-request-1",
      prompt,
      backend: { profile: starting },
      requestBackend: async (_profile, { body }) => {
        calls.push(body);
        const { note: _note, place, name: _name, prepareOnly: _prepareOnly, ...settings } = body;
        return backendResult({
          schemaVersion: 1,
          receipt: receipt({ ...settings, projectId: place.projectId, agentName: handle, agentNameSupplied: true,
            promptDigest: `sha256:${createHash("sha256").update(prompt).digest("hex")}` }),
          place: { kind: "project", projectId: "dure", path: "/repo/dure" },
          conversation: null,
        });
      },
    });
    const report = await ask("Phone messages", "phone-messages");
    expect(report.error).toBeUndefined();
    expect(calls[0].name).toBe("Phone messages");
    expect(report.receipt.plan.request.agentName).toBe("phone-messages");
    // A handle is the caller's own: no backend may answer with another.
    expect((await ask("lead-auth", "lead-auth")).error).toBeUndefined();
    expect((await ask("lead-auth", "other")).error.code).toBe("backend_agent_spawn_identity_mismatch");
  });

  it("records that the caller gave the Run's name only on a backend that records it", async () => {
    const calls = [];
    const recording = profile();
    recording.expected.capabilities.push("agent_spawn.agent_name_supplied.v1");
    const options = {
      action: "preview",
      projectId: "dure",
      providerId: "codex",
      agentName: "lead-auth",
      agentNameSupplied: true,
      worktree: worktree(),
      idempotencyKey: "spawn-request-1",
      prompt,
      backend: { profile: recording },
      requestBackend: async (_profile, backendRequest) => {
        calls.push(backendRequest);
        return backendResult({ schemaVersion: 1, receipt: receipt(backendRequest.body) });
      },
    };
    const report = await collectAgentSpawnQuery(options);
    expect(calls[0].body).toMatchObject({ agentName: "lead-auth", agentNameSupplied: true });
    expect(calls[0].requiredCapabilities).toContain("agent_spawn.agent_name_supplied.v1");
    expect(report.receipt.plan.request.agentNameSupplied).toBe(true);

    // A plan recorded before the fact replays without it.
    const replayed = await collectAgentSpawnQuery({
      ...options,
      requestBackend: async (_profile, backendRequest) => {
        calls.push(backendRequest);
        const { agentNameSupplied: _recorded, ...before } = backendRequest.body;
        return backendResult({ schemaVersion: 1, receipt: receipt(before) });
      },
    });
    expect(replayed.error).toBeUndefined();
    expect(replayed.receipt.plan.request).not.toHaveProperty("agentNameSupplied");

    // An older backend starts the Run all the same, without the fact; a
    // made-up name sends none.
    for (const overrides of [{ backend: { profile: profile() } }, { agentNameSupplied: false }]) {
      await collectAgentSpawnQuery({ ...options, ...overrides });
      expect(calls.at(-1).body).not.toHaveProperty("agentNameSupplied");
      expect(calls.at(-1).requiredCapabilities).not.toContain("agent_spawn.agent_name_supplied.v1");
    }
  });

  it.each(["goose", "cline"])("passes provider rules to an older backend for a %s hand-off after command-line validation", async (provider) => {
    const { opts } = parseLaunchArgs("run", ["--hand-off", "--provider", provider, prompt]);
    expect(runUsageProblem(opts, {
      prompt, positionalPrompt: opts.rest.join(" "), mergePolicies: [], sendDeliveries: [], notifyModes: [],
    })).toBeNull();
    const { handOff, permissionOverride } = runPermissions(opts);
    const intent = { providerId: opts.provider, agentName: `${provider}-1`, permissionOverride };
    const calls = [];
    const report = await collectAgentSpawnQuery({
      action: "preview",
      projectId: "dure",
      ...intent,
      handOff,
      worktree: worktree(),
      idempotencyKey: "spawn-request-1",
      prompt,
      backend: { profile: profile() },
      requestBackend: async (_profile, query) => {
        calls.push(query);
        return backendResult({ schemaVersion: 1, receipt: receipt(request(intent)) });
      },
    });
    expect(report.complete).toBe(true);
    expect(calls.map(({ body }) => body.permissionOverride)).toEqual(["require_approvals"]);
    expect(calls[0].body).not.toHaveProperty("handOff");
    expect(calls[0].requiredCapabilities).not.toContain("agent_spawn.command_approval.v1");
    expect(report.receipt.plan.request.permissionMode).toBe("default");
  });

  it.each(["codex", "claude"])(
    "%s inherits the backend provider permission default when the one-run override is omitted",
    async (providerId) => {

      const calls = [];
      const agentName = `${providerId}-1`;
      const inheritedReceipt = receipt(
        request({ providerId, agentName }),
        "skip_permissions",
      );
      inheritedReceipt.plan.providerLaunchDefaults.revision = 7;

      const report = await collectAgentSpawnQuery({
        action: "preview",
        projectId: "dure",
        providerId,
        agentName,
        worktree: worktree(),
        idempotencyKey: "spawn-request-1",
        prompt,
        backend: { profile: profile() },
        requestBackend: async (_profile, backendRequest) => {
          calls.push(backendRequest);
          return backendResult({ schemaVersion: 1, receipt: inheritedReceipt });
        },
      });

      expect(report).toMatchObject({
        complete: true,
        receipt: {
          plan: {
            request: { permissionMode: "skip_permissions" },
            providerLaunchDefaults: {
              revision: 7,
              permissionOverride: null,
            },
          },
        },
      });
      expect(calls[0].body).not.toHaveProperty("permissionMode");
      expect(calls[0].body).not.toHaveProperty("permissionOverride");
    },
  );

  it("reads by exact identity and reports an absent receipt without mutation", async () => {
    const calls = [];
    const found = await collectAgentSpawnQuery({
      action: "status",
      operationId: "spawn-0123456789abcdef0123456789abcdef",
      backend: { profile: profile() },
      requestBackend: async (_profile, backendRequest) => {
        calls.push(backendRequest);
        return backendResult({
          schemaVersion: 1,
          receipt: receipt(request({ permissionOverride: "auto_edit" })),
        });
      },
    });
    const missing = await collectAgentSpawnQuery({
      action: "status",
      idempotencyKey: "missing-key",
      backend: { profile: profile() },
      requestBackend: async (_profile, backendRequest) => {
        calls.push(backendRequest);
        return backendResult({ schemaVersion: 1, receipt: null });
      },
    });

    expect(calls).toEqual([
      {
        operation: "agent_spawn.status",
        requiredCapabilities: ["agent_spawn.status"],
        body: {
          schemaVersion: 1,
          operationId: "spawn-0123456789abcdef0123456789abcdef",
        },
      },
      {
        operation: "agent_spawn.status",
        requiredCapabilities: ["agent_spawn.status"],
        body: { schemaVersion: 1, idempotencyKey: "missing-key" },
      },
    ]);
    expect(found).toMatchObject({
      found: true,
      receipt: {
        plan: {
          request: { permissionMode: "auto_edit" },
          providerLaunchDefaults: { permissionOverride: "auto_edit" },
        },
      },
    });
    expect(missing.found).toBe(false);
    expect(agentSpawnQueryExitCode(missing)).toBe(1);
  });

  it.each([
    { operationId: "different-operation" },
    { idempotencyKey: "different-request-key" },
  ])("rejects a status receipt for another exact request: %j", async (identity) => {
    const report = await collectAgentSpawnQuery({
      action: "status", ...identity, backend: { profile: profile() },
      requestBackend: async () => backendResult({ schemaVersion: 1, receipt: receipt() }),
    });
    expect(report).toMatchObject({
      kind: "dure.agent_spawn.error",
      error: { code: "backend_agent_spawn_identity_mismatch" },
    });
  });

  it.each([{ agentId: null }, { workspaceId: 7 }])(
    "refuses a status receipt whose plan identity is not a string: %j",
    async (identity) => {
      const value = receipt();
      const report = await collectAgentSpawnQuery({
        action: "status", operationId: value.operationId, backend: { profile: profile() },
        requestBackend: async () => backendResult({
          schemaVersion: 1, receipt: { ...value, plan: { ...value.plan, ...identity } },
        }),
      });
      expect(report).toMatchObject({
        kind: "dure.agent_spawn.error",
        error: { code: "backend_agent_spawn_payload_invalid" },
      });
    },
  );

  it("keeps status compatible with later journal recovery states", async () => {
    const retry = {
      ...receipt(),
      state: "retry_required",
      lastSequence: 3,
      recovery: {
        kind: "retry_required",
        stage: "worktree",
        failed_attempt: 1,
        error_code: "worktree_create_failed",
        inputs: {
          stage: "worktree",
          workspace_id: "workspace-0123456789abcdef0123456789abcdef",
          project_root_id: "root_0123456789abcdef0123456789abcdef",
          repository_id: "repo_fedcba9876543210fedcba9876543210",
          policy: worktree(),
        },
      },
      updatedAtMs: 1_700_000_000_002,
    };
    const report = await collectAgentSpawnQuery({
      action: "status",
      idempotencyKey: "spawn-request-1",
      backend: { profile: profile() },
      requestBackend: async () =>
        backendResult({ schemaVersion: 1, receipt: retry }),
    });

    expect(report).toMatchObject({
      kind: "dure.agent_spawn.status",
      complete: true,
      receipt: {
        state: "retry_required",
        recovery: { kind: "retry_required", stage: "worktree" },
      },
    });
  });

  /** A failed stage may carry one line of evidence beside its code. The CLI
   *  must read those receipts — they are exactly the ones an operator opens
   *  when a spawn failed — while still refusing evidence that is not one
   *  bounded line. */
  it("reads the evidence a failed stage carries, and refuses an unbounded one", async () => {
    const withDetail = (detail) => ({
      ...receipt(),
      state: "retry_required",
      lastSequence: 3,
      recovery: {
        kind: "retry_required",
        stage: "worktree",
        failed_attempt: 1,
        error_code: "worktree_create_failed",
        error_detail: detail,
        inputs: {
          stage: "worktree",
          workspace_id: "workspace-0123456789abcdef0123456789abcdef",
          project_root_id: "root_0123456789abcdef0123456789abcdef",
          repository_id: "repo_fedcba9876543210fedcba9876543210",
          policy: worktree(),
        },
      },
      updatedAtMs: 1_700_000_000_002,
    });
    const status = (value) =>
      collectAgentSpawnQuery({
        action: "status",
        idempotencyKey: "spawn-request-1",
        backend: { profile: profile() },
        requestBackend: async () =>
          backendResult({ schemaVersion: 1, receipt: withDetail(value) }),
      });

    const failed = await status("host_exited_before_ready: capability boundary");
    expect(failed).toMatchObject({
      receipt: {
        recovery: {
          kind: "retry_required",
          error_detail: "host_exited_before_ready: capability boundary",
        },
      },
    });
    // The text an operator reads names the stage that stopped, not only its code.
    expect(formatAgentSpawnQuery(failed)).toContain(
      "stage\tworktree\nerror\tworktree_create_failed\n" +
        "detail\thost_exited_before_ready: capability boundary",
    );

    // A newline would let a log dump ride into the journal record: the reader
    // refuses the receipt rather than passing it on (2 = contract violation,
    // the same answer as any other malformed receipt).
    const unbounded = await status("first line\nsecond line");
    expect(agentSpawnQueryExitCode(unbounded)).toBe(2);
  });

  it("rejects divergent ownership, extra fields, and typed remote failures", async () => {
    const divergent = await collectAgentSpawnQuery({
      action: "preview",
      projectId: "dure",
      providerId: "codex",
      agentName: "codex-1",
      worktree: worktree(),
      idempotencyKey: "spawn-request-1",
      prompt,
      backend: { profile: profile() },
      requestBackend: async () =>
        backendResult({
          schemaVersion: 1,
          receipt: receipt(request({ agentName: "other-agent" })),
        }),
    });
    const injected = await collectAgentSpawnQuery({
      action: "status",
      idempotencyKey: "spawn-request-1",
      backend: { profile: profile() },
      requestBackend: async () =>
        backendResult({
          schemaVersion: 1,
          receipt: { ...receipt(), prompt: "leak" },
        }),
    });
    const forgedProgress = await collectAgentSpawnQuery({
      action: "status",
      idempotencyKey: "spawn-request-1",
      backend: { profile: profile() },
      requestBackend: async () =>
        backendResult({
          schemaVersion: 1,
          receipt: {
            ...receipt(),
            recovery: {
              kind: "continue",
              stage: "runtime_launch",
              next_attempt: 1,
            },
          },
        }),
    });
    const remoteFailure = await collectAgentSpawnQuery({
      action: "status",
      idempotencyKey: "spawn-request-1",
      backend: { profile: profile() },
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: {
            code: "agent_spawn_idempotency_conflict",
            message: "/private/path secret",
          },
        });
      },
    });

    expect(divergent.error.code).toBe("backend_agent_spawn_identity_mismatch");
    expect(injected.error.code).toBe("backend_agent_spawn_payload_invalid");
    expect(forgedProgress.error.code).toBe("backend_agent_spawn_payload_invalid");
    expect(remoteFailure.error).toEqual({
      code: "backend_transport_remote_error",
      message: "the backend rejected the request",
      profileId: "remote-a",
      remoteCode: "agent_spawn_idempotency_conflict",
    });
    expect(JSON.stringify(remoteFailure)).not.toContain("/private/path secret");
  });

  it.each(["retry_same", "terminal"])("explains explicit project registration for a %s backend refusal", async (disposition) => {
    const calls = [];
    const { report } = await collectAgentRun({
      projectPath: "/unregistered/local-or-remote-directory",
      providerId: "codex",
      agentName: "unregistered-project",
      prompt,
      idempotencyKey: "unregistered-project-1",
      backend: { profile: profile() },
      requestBackend: async (_profile, request) => {
        calls.push(request.operation);
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_spawn_project_not_found", disposition, message: "/private/path secret" },
        });
      },
    });
    expect(calls).toEqual(["agent_spawn.preview"]);
    expect(report.error).toMatchObject({
      remoteCode: "agent_spawn_project_not_found",
      disposition: "terminal",
    });
    expect(report.error.message).toContain("dure projects register <project-id> --path <absolute-path>");
    expect(report.error.message).toContain("same --backend");
    expect(formatAgentSpawnQuery(report)).toContain(report.error.message);
    expect(JSON.stringify(report)).not.toContain("/private/path secret");
    expect(JSON.stringify(report)).not.toContain("/unregistered/local-or-remote-directory");
    expect(agentSpawnQueryExitCode(report)).toBe(2);
  });

  it("rejects an ambiguous selector or unapplyable prompt before transport", async () => {
    let calls = 0;
    const common = {
      action: "preview",
      projectId: "dure",
      providerId: "codex",
      agentName: "codex-1",
      worktree: worktree(),
      idempotencyKey: "spawn-request-1",
      backend: { profile: profile() },
      requestBackend: async () => {
        calls += 1;
        return backendResult({ schemaVersion: 1, receipt: receipt() });
      },
    };
    for (const overrides of [
      { projectPath: "/remote/dure", prompt },
      { projectId: null, prompt },
      { prompt: "invalid\u0000prompt" },
    ]) {
      const report = await collectAgentSpawnQuery({ ...common, ...overrides });
      expect(report.error.code).toBe("agent_spawn_request_invalid");
    }
    expect(calls).toBe(0);
  });

  describe("a prompt that can't be sent", () => {
    const requests = {
      preview: { action: "preview", projectId: "dure", providerId: "codex", agentName: "codex-1",
        worktree: worktree(), idempotencyKey: "spawn-request-1" },
      apply: { action: "apply", operationId: "spawn-1", planToken: `sha256:${"a".repeat(64)}`, expectedLastSequence: 1 },
    };
    const send = async (request, sent) => {
      const calls = [];
      const report = await collectAgentSpawnQuery({
        ...request,
        prompt: sent,
        backend: { profile: profile() },
        requestBackend: async (_profile, backendRequest) => {
          calls.push(backendRequest.operation);
          throw new Error("no backend here");
        },
      });
      return { calls, report };
    };

    it.each(["preview", "apply"])("is refused by its length before transport, with both numbers (%s)", async (action) => {
      for (const [sent, promptBytes, shown] of [
        ["x".repeat(16_508), 16_508, "16,508"],
        // Bytes count, not characters.
        ["한".repeat(5_462), 16_386, "16,386"],
      ]) {
        const { calls, report } = await send(requests[action], sent);
        expect(calls).toEqual([]);
        expect(report.error).toMatchObject({
          code: "agent_spawn_request_invalid",
          disposition: "terminal",
          reasonCode: "prompt_too_long",
          details: { promptBytes, maxPromptBytes: 16_384 },
        });
        const text = formatAgentSpawnQuery(report);
        expect(text).toContain("agent_spawn_request_invalid");
        expect(text).toContain(`The prompt has ${shown} bytes; at most 16,384 fit.`);
        expect(text).toContain("in a file on the computer the agent runs on");
        expect(agentSpawnQueryExitCode(report)).toBe(2);
      }
    });

    it("is refused by its control character, which the report names", async () => {
      for (const [sent, character] of [
        ["one\ntwo\u0000", "U+0000"],
        ["one\r\ntwo", "U+000D"],
        ["😀\u0085", "U+0085"],
      ]) {
        const { calls, report } = await send(requests.preview, sent);
        expect(calls).toEqual([]);
        expect(report.error).toMatchObject({
          code: "agent_spawn_request_invalid",
          reasonCode: "prompt_control_character",
          details: { character },
        });
        expect(formatAgentSpawnQuery(report)).toContain(`The prompt has the control character ${character}.`);
      }
    });

    it("is sent at exactly the limit, with tabs and line breaks", async () => {
      const { calls } = await send(requests.preview, `\t\n${"x".repeat(16_382)}`);
      expect(calls).toEqual(["agent_spawn.preview"]);
    });

    it("is not named when another field is refused", async () => {
      const { report } = await send({ ...requests.preview, projectId: "Not A Slug" }, prompt);
      expect(report.error).toEqual({ code: "agent_spawn_request_invalid" });
    });
  });
});

function remoteProfile() {
  return {
    id: "remote-a",
    default: true,
    transport: {
      kind: "ssh",
      host: "remote-a.example.test",
      port: 22,
      user: "dure",
      endpoint: { kind: "tcp", host: "127.0.0.1", port: 6767 },
      batchMode: true,
      strictHostKeyChecking: "yes",
      connectTimeoutMs: 1_000,
    },
    auth: { kind: "identity_file", reference: "credential-profile:remote-a" },
    trust: { kind: "known_hosts", reference: "known-hosts-profile:remote-a" },
    expected: {
      backendId: "remote-a-backend",
      generation: "remote-a-generation-1",
      protocol: {
        minimum: { major: 1, minor: 0 },
        maximum: { major: 1, minor: 0 },
      },
      capabilities: ["agent_spawn.preview.v2", "agent_spawn.status"],
    },
    deadlineMs: FUNCTIONAL_DEADLINE_MS,
  };
}

function installRemoteFixture(root) {
  mkdirSync(root, { recursive: true });
  writeFileSync(
    join(root, "backend-profiles.json"),
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [remoteProfile()],
    }),
    { mode: 0o600 },
  );
  const identity = join(root, "remote-a-identity");
  const knownHosts = join(root, "remote-a-known-hosts");
  writeFileSync(identity, "private material", { mode: 0o600 });
  writeFileSync(knownHosts, "remote-a.example.test fixture", { mode: 0o600 });
  writeFileSync(
    join(root, "backend-ssh-references.json"),
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_ssh_references",
      references: [
        {
          reference: "credential-profile:remote-a",
          kind: "identity_file",
          path: identity,
        },
        {
          reference: "known-hosts-profile:remote-a",
          kind: "known_hosts_file",
          path: knownHosts,
        },
      ],
    }),
    { mode: 0o600 },
  );
  const bin = join(root, "bin");
  const log = join(root, "ssh-observation.json");
  mkdirSync(bin);
  const ssh = join(bin, "ssh");
  writeFileSync(
    ssh,
    `#!/usr/bin/env node
const { readFileSync, writeFileSync } = require("node:fs");
const request = JSON.parse(readFileSync(0, "utf8"));
const argv = process.argv.slice(2);
const materials = Object.fromEntries([
  ["identity", "IdentityFile="],
  ["knownHosts", "UserKnownHostsFile="],
].map(([name, prefix]) => {
  const path = argv.find(value => value.startsWith(prefix)).slice(prefix.length);
  return [name, { path, contents: readFileSync(path, "utf8") }];
}));
writeFileSync(process.env.DURE_AGENT_SPAWN_LOG, JSON.stringify({ argv, request, materials }));
const operationId = "spawn-0123456789abcdef0123456789abcdef";
const permissionOverride = request.body.permissionOverride ?? null;
const spawnRequest = {
  ...request.body,
  providerConversationRef: request.body.providerConversationRef ?? null,
  permissionMode: permissionOverride === "auto_edit"
    ? "auto_edit"
    : permissionOverride === "bypass_approvals"
      ? "skip_permissions"
      : "default"
};
delete spawnRequest.permissionOverride;
const receipt = {
  schemaVersion: 1,
  operationId,
  plan: {
    schemaVersion: 1,
    operationId,
    authority: {
      backendId: request.expected.backendId,
      backendGeneration: request.expected.generation,
      projectId: "dure",
      rootId: "root_0123456789abcdef0123456789abcdef",
      repositoryId: "repo_fedcba9876543210fedcba9876543210"
    },
    request: spawnRequest,
    agentId: "agent-0123456789abcdef0123456789abcdef",
    workspaceId: "workspace-0123456789abcdef0123456789abcdef",
    sessionId: "session-0123456789abcdef0123456789abcdef",
    runtime: { runtimeKindId: "runtime.hmux", requiredCapabilities: ["provider-launch", "session-create"] },
    providerLaunchDefaults: {
      schemaVersion: 1,
      revision: 0,
      fingerprint: "sha256:${"c".repeat(64)}",
      permissionOverride
    },
    planToken: "sha256:${"b".repeat(64)}"
  },
  state: "applying",
  lastSequence: 1,
  completed: [],
  recovery: { kind: "continue", stage: "worktree", next_attempt: 1 },
  terminalCode: null,
  createdAtMs: 1700000000000,
  updatedAtMs: 1700000000000
};
process.stdout.write(JSON.stringify({
  schemaVersion: 1,
  apiVersion: "dure.backend-transport/v1",
  kind: "dure.backend.response",
  requestId: request.requestId,
  backend: {
    id: request.expected.backendId,
    generation: request.expected.generation,
    protocol: { major: 1, minor: 0 },
    capabilities: ["agent_spawn.preview.v2", "agent_spawn.status"],
    observedAtMs: Date.now()
  },
  result: { schemaVersion: 1, receipt }
}));
`,
  );
  chmodSync(ssh, 0o755);
  return { bin, log, identity, knownHosts };
}

/** A backend (the preview fixture unless another is given) that also lists
 * one registered account, `work`. */
function installAccountRemoteFixture(root, installBackend = installRemoteFixture) {
  const remote = installBackend(root);
  const profilesPath = join(root, "backend-profiles.json");
  const profiles = JSON.parse(readFileSync(profilesPath, "utf8"));
  const { capabilities } = profiles.profiles[0].expected;
  capabilities.push("account_recovery.v1");
  writeFileSync(profilesPath, JSON.stringify(profiles), { mode: 0o600 });
  const ssh = join(remote.bin, "ssh");
  renameSync(ssh, join(remote.bin, "ssh-backend"));
  writeFileSync(
    ssh,
    `#!/usr/bin/env node
const { execFileSync } = require("node:child_process");
const { appendFileSync, readFileSync } = require("node:fs");
const { join } = require("node:path");
const input = readFileSync(0, "utf8");
const request = JSON.parse(input);
appendFileSync(process.env.DURE_AGENT_SPAWN_LOG + ".operations", request.operation + "\\n");
const response = request.operation === "provider_recovery.get"
  ? {
      schemaVersion: 1,
      apiVersion: "dure.backend-transport/v1",
      kind: "dure.backend.response",
      requestId: request.requestId,
      backend: {
        id: request.expected.backendId,
        generation: request.expected.generation,
        protocol: { major: 1, minor: 0 },
        capabilities: [],
        observedAtMs: Date.now()
      },
      result: {
        schemaVersion: 1,
        profiles: [{
          schemaVersion: 1,
          providerId: request.body.providerId,
          referenceId: "work",
          credentialGeneration: "generation-2"
        }]
      }
    }
  : JSON.parse(execFileSync(join(__dirname, "ssh-backend"), process.argv.slice(2), { input }));
// The backend resolves the base of a dedicated checkout when none was given.
const worktree = response.result?.receipt?.plan.request.worktree;
if (worktree?.kind === "dedicated" && worktree.base_commit_sha === undefined) {
  worktree.base_commit_sha = "${"c".repeat(40)}";
}
response.backend.capabilities = ${JSON.stringify(capabilities)};
process.stdout.write(JSON.stringify(response));
`,
  );
  chmodSync(ssh, 0o755);
  return remote;
}

/** A preview backend that records a Run's parent Session. */
function installParentRemoteFixture(root) {
  const remote = installRemoteFixture(root);
  const profilesPath = join(root, "backend-profiles.json");
  const profiles = JSON.parse(readFileSync(profilesPath, "utf8"));
  profiles.profiles[0].expected.capabilities.push("agent_spawn.parent_link.v1");
  writeFileSync(profilesPath, JSON.stringify(profiles), { mode: 0o600 });
  const ssh = join(remote.bin, "ssh");
  renameSync(ssh, join(remote.bin, "ssh-preview"));
  writeFileSync(
    ssh,
    `#!/usr/bin/env node
const { execFileSync } = require("node:child_process");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const input = readFileSync(0, "utf8");
const response = JSON.parse(execFileSync(join(__dirname, "ssh-preview"), process.argv.slice(2), { input }));
response.backend.capabilities.push("agent_spawn.parent_link.v1");
process.stdout.write(JSON.stringify(response));
`,
  );
  chmodSync(ssh, 0o755);
  return remote;
}

function installRunRemoteFixture(root, extraCapabilities = []) {
  const remote = installRemoteFixture(root);
  const profilesPath = join(root, "backend-profiles.json");
  const profiles = JSON.parse(readFileSync(profilesPath, "utf8"));
  profiles.profiles[0].expected.capabilities.push(
    "agent_spawn.start.v1",
    ...extraCapabilities,
    "agent_spawn.apply",
    "agent_spawn.presentation_project.v1",
    "agent_spawn.send_delivery.v1",
  );
  writeFileSync(profilesPath, JSON.stringify(profiles), { mode: 0o600 });
  const ssh = join(remote.bin, "ssh");
  writeFileSync(
    ssh,
    `#!/usr/bin/env node
const { existsSync, readFileSync, writeFileSync } = require("node:fs");
const request = JSON.parse(readFileSync(0, "utf8"));
if (request.operation === "backend.release" && process.env.DURE_AGENT_SPAWN_FIXTURE_RELEASE) {
  process.stdout.write(JSON.stringify({
    schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
    requestId: request.requestId,
    backend: { id: request.expected.backendId, generation: request.expected.generation, protocol: { major: 1, minor: 0 },
      // Listed apart from the plan's own list, which other tests rewrite.
      capabilities: ["agent_spawn.start.v1",
    "agent_spawn.apply", "agent_spawn.presentation_project.v1", "agent_spawn.preview.v2",
        "agent_spawn.status", "agent_spawn.send_delivery.v1"], observedAtMs: Date.now() },
    result: { schemaVersion: 1, version: process.env.DURE_AGENT_SPAWN_FIXTURE_RELEASE },
  }));
  process.exit(0);
}
const log = process.env.DURE_AGENT_SPAWN_LOG;
const observations = existsSync(log) ? JSON.parse(readFileSync(log, "utf8")) : [];
observations.push({ argv: process.argv.slice(2), request });
writeFileSync(log, JSON.stringify(observations));
const operationId = "spawn-0123456789abcdef0123456789abcdef";
const planToken = "sha256:${"b".repeat(64)}";
const selectorRequest = observations[0].request.body;
const spawnRequest = { ...selectorRequest };
if (observations[0].request.operation === "agent_spawn.start") {
  const { createHash } = require("node:crypto");
  spawnRequest.agentName = selectorRequest.name ?? "check-the-work";
  spawnRequest.agentNameSupplied = true;
  spawnRequest.projectId = selectorRequest.place.projectId ?? "dure";
  spawnRequest.promptDigest = "sha256:" + createHash("sha256").update(selectorRequest.note).digest("hex");
  for (const field of ["place", "note", "name", "attachments", "prepareOnly", "startedByAgent"]) delete spawnRequest[field];
}
const permissionOverride = selectorRequest.permissionOverride ?? null;
delete spawnRequest.permissionOverride;
delete spawnRequest.includePresentationProject;
spawnRequest.providerConversationRef = selectorRequest.providerConversationRef ?? null;
spawnRequest.permissionMode = permissionOverride === "auto_edit"
  ? "auto_edit"
  : permissionOverride === "bypass_approvals"
    ? "skip_permissions"
    : "default";
if (spawnRequest.projectPath !== undefined) {
  delete spawnRequest.projectPath;
  spawnRequest.projectId = "dure";
}
if (spawnRequest.worktree?.kind === "dedicated" && spawnRequest.worktree.base_commit_sha === undefined) {
  spawnRequest.worktree = { ...spawnRequest.worktree, base_commit_sha: "${"a".repeat(40)}" };
}
const plan = {
  schemaVersion: 1,
  operationId,
  authority: {
    backendId: request.expected.backendId,
    backendGeneration: request.expected.generation,
    projectId: "dure",
    rootId: "root_0123456789abcdef0123456789abcdef",
    repositoryId: "repo_fedcba9876543210fedcba9876543210"
  },
  request: spawnRequest,
  agentId: "agent-0123456789abcdef0123456789abcdef",
  workspaceId: "workspace-0123456789abcdef0123456789abcdef",
  sessionId: "session-0123456789abcdef0123456789abcdef",
  runtime: { runtimeKindId: "runtime.hmux", requiredCapabilities: ["provider-launch", "session-create"] },
  providerLaunchDefaults: {
    schemaVersion: 1,
    revision: 0,
    fingerprint: "sha256:${"c".repeat(64)}",
    permissionOverride
  },
  planToken
};
const createdAtMs = 1700000000000;
const session = {
  sessionId: plan.sessionId,
  workspaceId: plan.workspaceId,
  providerId: "codex",
  runnerPrincipal: "runner-principal-1",
  runnerInstance: "runner-instance-1",
  channelEpoch: "1",
  hostInstanceId: "host-instance-1",
  terminalEpoch: "terminal-epoch-1"
};
const applyState = process.env.DURE_AGENT_SPAWN_FIXTURE_APPLY_STATE || "succeeded";
const applied = request.operation === "agent_spawn.apply" || (request.operation === "agent_spawn.start" && !request.body.prepareOnly);
const succeeded = applied && applyState === "succeeded";
const promptUncertain = applied && applyState === "prompt_delivery_uncertain";
// "login": Codex sat on its sign-in screen, so the carried prompt is queued.
const startupGate = promptUncertain ? process.env.DURE_AGENT_SPAWN_FIXTURE_STARTUP_GATE : undefined;
const dedicated = plan.request.worktree.kind === "dedicated";
const directoryName = dedicated
  ? plan.request.worktree.branch.split("/").filter(Boolean).at(-1).replace(/[^A-Za-z0-9_-]/g, "-")
  : null;
const completed = applied ? [
  {
    stage: "worktree",
    attempt: 1,
    inputs: {
      stage: "worktree",
      workspace_id: plan.workspaceId,
      project_root_id: plan.authority.rootId,
      repository_id: plan.authority.repositoryId,
      policy: plan.request.worktree
    },
    evidence: dedicated
      ? {
          stage: "worktree",
          workspace_id: plan.workspaceId,
          disposition: "created_dure_owned",
          lease: {
            lease_id: "workspace-lease:" + plan.workspaceId,
            directory_name: directoryName,
            retirement_id: "workspace-retire:" + plan.workspaceId
          }
        }
      : { stage: "worktree", workspace_id: plan.workspaceId, disposition: "adopted_existing" }
  },
  {
    stage: "runtime_launch",
    attempt: 1,
    inputs: {
      stage: "runtime_launch",
      agent_id: plan.agentId,
      workspace_id: plan.workspaceId,
      session_id: plan.sessionId,
      runtime_kind_id: "runtime.hmux",
      provider_id: "codex",
      provider_conversation_ref: plan.request.providerConversationRef,
      permission_mode: plan.request.permissionMode,
      ...(plan.request.model === undefined ? {} : { model: plan.request.model }),
      ...(plan.request.effort === undefined ? {} : { effort: plan.request.effort }),
      ...(plan.request.setupCommand === undefined
        ? {}
        : { setup_command: plan.request.setupCommand })
    },
    evidence: {
      stage: "runtime_launch",
      session,
      // A gate met only after a typed prompt is named by the prompt delivery.
      ...(startupGate && !process.env.DURE_AGENT_SPAWN_FIXTURE_GATE_AFTER_PROMPT
        ? { startup_gate: { kind: startupGate, launch_prompt_carried: true } }
        : {})
    }
  },
  ...(plan.request.promptDigest === null || promptUncertain ? [] : [{
    stage: "prompt_delivery",
    attempt: 1,
    inputs: { stage: "prompt_delivery", session_id: plan.sessionId, prompt_digest: plan.request.promptDigest },
    evidence: { stage: "prompt_delivery", session_id: plan.sessionId, delivery_id: "input-request-1" }
  }])
] : [];
const receipt = {
  schemaVersion: 1,
  operationId,
  plan,
  state: succeeded ? "succeeded" : promptUncertain ? "prompt_delivery_uncertain" : "applying",
  lastSequence: succeeded ? (plan.request.promptDigest === null ? 6 : 8) : promptUncertain ? 7 : 1,
  completed,
  recovery: succeeded
    ? { kind: "none" }
    : promptUncertain
      ? {
          kind: "do_not_replay_prompt",
          attempt: 1,
          inputs: {
            stage: "prompt_delivery",
            session_id: plan.sessionId,
            prompt_digest: plan.request.promptDigest
          },
          ...(startupGate === "login"
            ? {
                error_code: "agent_spawn_prompt_behind_login",
                error_detail: "Codex is showing its sign-in screen because the selected account's login is missing or expired"
              }
            : startupGate === "workspace_trust"
              ? {
                  error_code: "agent_spawn_prompt_behind_workspace_trust",
                  error_detail: "Claude Code is asking whether to trust this folder before it reads anything"
                }
              : { error_code: "workflow_prompt_provider_exited" })
        }
      : { kind: "continue", stage: "worktree", next_attempt: 1 },
  terminalCode: null,
  createdAtMs,
  updatedAtMs: succeeded ? createdAtMs + 7 : createdAtMs
};
process.stdout.write(JSON.stringify({
  schemaVersion: 1,
  apiVersion: "dure.backend-transport/v1",
  kind: "dure.backend.response",
  requestId: request.requestId,
  backend: {
    id: request.expected.backendId,
    generation: request.expected.generation,
    protocol: { major: 1, minor: 0 },
    capabilities: [
      "agent_spawn.start.v1",
      ...${JSON.stringify(extraCapabilities)},
    "agent_spawn.apply",
      "agent_spawn.presentation_project.v1",
      "agent_spawn.preview.v2",
      "agent_spawn.send_delivery.v1",
      "agent_spawn.status"
    ],
    observedAtMs: Date.now()
  },
  result: {
    schemaVersion: 1,
    receipt,
    ...(request.operation === "agent_spawn.start" ? {
      place: { kind: "project", projectId: "dure", path: "/remote/dure" },
      conversation: request.body.prepareOnly || request.body.startedByAgent ? null : { conversation: "personal-start", seq: 1 },
    } : {}),
    ...((request.operation === "agent_spawn.preview" && request.body.includePresentationProject) || request.operation === "agent_spawn.start"
      ? {
          presentationProject: {
            projectId: plan.authority.projectId,
            rootId: plan.authority.rootId,
            repositoryId: plan.authority.repositoryId,
            root: "/remote/dure"
          }
        }
      : {})
  }
}));
`,
  );
  chmodSync(ssh, 0o755);
  return remote;
}

function functionalArguments(args) {
  return args.includes("--deadline-ms")
    ? args
    : [...args.slice(0, args[0] === "spawn" && ["preview", "apply", "status"].includes(args[1]) ? 2 : 1),
      "--deadline-ms", String(FUNCTIONAL_DEADLINE_MS),
      ...args.slice(args[0] === "spawn" && ["preview", "apply", "status"].includes(args[1]) ? 2 : 1)];
}

function runCli(root, args, environment = {}, cwd = process.cwd(), input) {
  return spawnSync(process.execPath, [cliPath, ...functionalArguments(args)], {
    cwd,
    input,
    encoding: "utf8",
    env: {
      ...process.env,
      DURE_APP_CHANNEL: "stable",
      DURE_HOME: root,
      ...environment,
    },
  });
}

function runCliAsync(root, args, environment = {}, cwd = process.cwd(), entry = cliPath) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [entry, ...functionalArguments(args)], {
      cwd,
      env: {
        ...process.env,
        DURE_APP_CHANNEL: "stable",
        DURE_HOME: root,
        ...environment,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("close", (status, signal) => {
      resolve({ status, signal, stdout, stderr });
    });
  });
}

/** Listen on a free loopback port and publish it as the app's descriptor. */
async function listenAndPublishClient(root, server, capabilities, capabilityFeatures) {
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") {
    throw new Error("fixture client did not bind a TCP port");
  }
  writeFileSync(
    join(root, "server.json"),
    JSON.stringify({
      schemaVersion: 1,
      apiVersion: 1,
      packageVersion: "0.1.4",
      buildId: "0.1.4+fixture",
      port: address.port,
      token: "client-control-token",
      channel: "stable",
      generation: "client-generation-1",
      processId: 42,
      ...(capabilities ? { capabilities } : {}),
      ...(capabilityFeatures ? { capabilityFeatures } : {}),
    }),
    { mode: 0o600 },
  );
}

/** A running app whose published port accepts each connection and closes it
 * at once, as a broken app listener does (#908). */
async function installUnreachableAppFixture(root, capabilities) {
  let connections = 0;
  const server = createTcpServer((socket) => {
    connections += 1;
    socket.destroy();
  });
  await listenAndPublishClient(root, server, capabilities);
  return {
    connections: () => connections,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

async function installClientControlFixture(
  root,
  {
    reply,
    error: clientError = null,
    result: clientResult = null,
    interactionPreference,
    capabilities,
    capabilityFeatures,
  } = {},
) {
  const requests = [];
  const server = createServer((request, response) => {
    let source = "";
    request.setEncoding("utf8");
    request.on("data", (chunk) => {
      source += chunk;
    });
    request.on("end", () => {
      requests.push({
        method: request.method,
        url: request.url,
        authorization: request.headers.authorization,
        body: JSON.parse(source),
      });
      const answer = reply?.(requests.at(-1));
      response.writeHead(answer?.status ?? (clientError ? 409 : 200), {
        "Content-Type": "application/json",
      });
      if (answer) {
        response.end(JSON.stringify(answer.body));
        return;
      }
      if (request.url === "/agent/launch-preference" && interactionPreference !== undefined) {
        response.end(JSON.stringify({ ok: true, schemaVersion: 1, interactionPreference }));
        return;
      }
      response.end(
        JSON.stringify(
          clientError
            ? { ok: false, error: clientError }
            : (clientResult ?? {
                ok: true,
                pane: {
                  spaceId: "space-source",
                  desktopId: "space-source",
                  panelId: "agent:agent-0123456789abcdef0123456789abcdef",
                  agentId: "agent-0123456789abcdef0123456789abcdef",
                  sessionId: "session-0123456789abcdef0123456789abcdef",
                  workspaceId: "workspace-0123456789abcdef0123456789abcdef",
                  runtime: "hmux_managed_v1",
                  outcome: "created",
                },
              }),
        ),
      );
    });
  });
  await listenAndPublishClient(
    root,
    server,
    capabilities ??
      (interactionPreference !== undefined ? ["agent.launch_preference_v1"] : undefined),
    capabilityFeatures,
  );
  writeFileSync(
    join(root, "agents.json"),
    JSON.stringify({
      version: 3,
      updatedAt: Date.now(),
      agents: [],
      projects: [],
      clientPresentation: clientPresentation([
        {
          id: "space-source",
          name: "Source",
          kind: "desktop",
          panes: [managedPresentationPane()],
        },
      ]),
    }),
    { mode: 0o600 },
  );
  return {
    requests,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

describe("dure run and spawn CLI", () => {
  it("does not send a remote terminal launch even if a newer backend advertises it", async () => {
    const root = temporaryRoot();
    const capabilities = ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1",
      "agent_spawn.cloud_antigravity.v1", "account_recovery.v1"];
    const { profile, socketPath } = managedLocalCatalog(root, capabilities, { backendId: "fixture" });
    expect(startSupport(profile, { kind: "cloud", environmentId: "project_a" }, "antigravity").unsupported?.code)
      .toBe("agent_spawn_start_unsupported");
    const backend = localBackendServer(profile, () => ({}));
    try {
      await listen(backend.server, socketPath);
      const result = await runCliAsync(root, ["run", "--project", "dure", "--cloud", "--provider", "antigravity",
        "--env", "project_a", "--account", "work", "--no-parent", prompt], { HOME: root });
      expect(result.status).toBe(2);
      expect(result.stderr).toContain("This build cannot start");
      expect(backend.requests).toEqual([]);
    } finally { await new Promise((resolve) => backend.server.close(resolve)); }
  });

  it("requires the Claude writer even on a backend that already supports Codex Cloud", () => {
    const profile = { expected: { capabilities: ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"] } };
    expect(startSupport(profile, { kind: "cloud" }, "codex").unsupported).toBeUndefined();
    expect(startSupport(profile, { kind: "cloud" }, "claude").unsupported?.code).toBe("agent_spawn_start_unsupported");
    profile.expected.capabilities.push("agent_spawn.cloud_claude.v1");
    expect(startSupport(profile, { kind: "cloud" }, "antigravity").unsupported?.code).toBe("agent_spawn_start_unsupported");
  });
  it("lists published names for the requested account and project without starting a Run", async () => {
    const root = temporaryRoot();
    const capability = "agent_spawn.cloud_environments.v1";
    const { profile, socketPath } = managedLocalCatalog(root, [capability, "account_recovery.v1"], { backendId: "fixture" });
    const backend = localBackendServer(profile, ({ operation }) => {
      if (operation === "provider_recovery.get") return { schemaVersion: 1, profiles: [
        { schemaVersion: 1, providerId: "codex", referenceId: "work", credentialGeneration: "generation-2" },
      ] };
      return { schemaVersion: 1, environments: [], lastUsed: "org~asenvcfg_test",
        catalog: [{ id: "org~asenvcfg_test", name: "Linux checks", shared: true }] };
    });
    try {
      await listen(backend.server, socketPath);
      const list = (...args) => runCliAsync(root, ["run", "--cloud", "--list-environments", ...args], { HOME: root });
      const result = await list("--account", "work", "--project", "dure");
      expect(result.status, result.stdout + result.stderr).toBe(0);
      expect(result.stdout).toContain("* Linux checks (workspace)");
      expect(result.stdout + result.stderr).not.toContain("asenvcfg");
      const json = await list("--account", "work", "--json");
      expect(JSON.parse(json.stdout).environments).toMatchObject([{ selected: false }, { selected: true }]);
      const claude = await list("--provider", "claude");
      expect(claude.stdout).toContain("https://claude.ai/code");
      expect(backend.requests.some(({ operation }) => operation === "agent_spawn.start")).toBe(false);
      const reads = backend.requests.filter(({ operation }) => operation === "agent_spawn.cloud_environments");
      expect(reads).toHaveLength(2);
      expect(reads[0]).toMatchObject({ expected: { requiredCapabilities: [capability] }, body: {
        schemaVersion: 1, providerId: "codex", referenceId: "work", credentialGeneration: "generation-2",
        place: { kind: "project", projectId: "dure" },
      } });
      expect(reads[1].body.place.kind).toBe("current_directory");
      const unknown = await runCliAsync(root, ["run", "--cloud", "--account", "work", "--env", "Missing",
        "--project", "dure", "--no-parent", prompt], { HOME: root });
      expect(unknown.status).not.toBe(0);
      expect(unknown.stdout + unknown.stderr).toContain("No published environment");
      expect(backend.requests.some(({ operation }) => operation === "agent_spawn.start")).toBe(false);
    } finally { await new Promise((resolve) => backend.server.close(resolve)); }
  });

  it.each([
    ["codex", undefined, false], ["codex", "scope~asenvcfg_sample", true],
    ["codex", "scope~asenvcfg_sample", false, "Linux checks"],
    ["codex", "scope~asenvcfg_sample", false, null],
    ["codex", undefined, false, "default"],
    ["claude", undefined, false], ["claude", undefined, true],
    ["antigravity", "project_a", true],
  ])("starts a %s Cloud chat through New with environment %s and prompt file %s", async (providerId, environmentId, useFile, selection) => {
    const root = temporaryRoot();
    const capabilities = ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"];
    if (providerId === "claude") capabilities.push("agent_spawn.cloud_claude.v1");
    if (providerId === "antigravity") capabilities.push("agent_spawn.cloud_antigravity.v1");
    const { profile, socketPath } = managedLocalCatalog(root, [...capabilities, "account_recovery.v1",
      ...(selection !== undefined ? ["agent_spawn.cloud_environments.v1"] : [])], { backendId: "fixture" });
    const backend = localBackendServer(profile, ({ operation, body }) => {
      if (operation === "agent_spawn.cloud_environments") return { schemaVersion: 1, environments: [],
        lastUsed: "scope~asenvcfg_sample", catalog: [{ id: "scope~asenvcfg_sample", name: "Linux checks" }] };
      if (operation === "provider_recovery.get") {
        return { schemaVersion: 1, profiles: [{ schemaVersion: 1, providerId,
          referenceId: "work", credentialGeneration: "generation-2" }] };
      }
      const { note, place, name, prepareOnly, ...settings } = body;
      const intent = { ...settings, agentName: name, agentNameSupplied: true, projectId: place.projectId,
        promptDigest: `sha256:${createHash("sha256").update(note).digest("hex")}` };
      const applied = succeededStructuredReceipt(intent);
      const preview = receipt(intent);
      preview.plan = applied.plan;
      return { schemaVersion: 1, receipt: prepareOnly ? preview : applied,
        place: { kind: "project", projectId: place.projectId, path: root },
        conversation: prepareOnly ? null : { conversation: "personal-start", seq: 1 } };
    });
    try {
      await listen(backend.server, socketPath);
      let entry = cliPath;
      if (providerId === "antigravity") {
        // Enable the writer only inside a disposable CLI copy. The real
        // manifest is exercised unchanged by the refusal test above.
        const bundle = join(root, "cli");
        cpSync(new URL("../cli/", import.meta.url), bundle, { recursive: true });
        const path = join(bundle, "lib/control-plane-build-identity.json");
        const manifest = JSON.parse(readFileSync(path, "utf8"));
        manifest.identity.capabilities.push("agent_spawn.cloud_antigravity.v1");
        writeFileSync(path, JSON.stringify(manifest));
        entry = join(bundle, "dure.mjs");
      }
      const file = join(root, "cloud-brief.txt");
      if (useFile) writeFileSync(file, prompt);
      const result = await runCliAsync(root, [
        "run", "--cloud", "--project", "dure", "--name", "worker", "--no-parent", "--json",
        ...(providerId === "codex" ? [] : ["--provider", providerId]),
        ...(environmentId || selection !== undefined ? ["--account", "work"] : []),
        ...(selection === null || !(selection ?? environmentId) ? [] : ["--env", selection ?? environmentId]),
        ...(useFile ? ["--prompt-file", file] : [prompt]),
      ], { HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery") }, process.cwd(), entry);
      expect(result.status, result.stdout + result.stderr).toBe(0);
      expect(result.stdout + result.stderr).not.toContain(prompt);
      expect(JSON.parse(result.stdout).summary).toMatchObject({ state: "succeeded", interactionProfile: "structured_protocol" });
      const starts = backend.requests.filter(({ operation }) => operation === "agent_spawn.start");
      expect(starts.map(({ body }) => body.prepareOnly)).toEqual([true, false]);
      for (const { expected, body } of starts) {
        expect(expected.requiredCapabilities).toEqual(expect.arrayContaining(capabilities));
        // This backend can't read conversations: the Run started all the same.
        if (providerId === "codex") expect(JSON.parse(result.stdout).summary.cloud).toEqual({ provider: "codex", pushRequest: null });
        if (providerId === "antigravity") expect(JSON.parse(result.stdout).summary.cloud).toMatchObject({
          delivery: "sent", provider: "antigravity", read: expect.stringContaining("dure read"),
        });
        if (providerId === "claude") expect(JSON.parse(result.stdout).summary.cloud).toMatchObject({
          delivery: "sent", provider: "claude", stop: "Open Claude to stop this cloud session.",
        });
        expect(body).toMatchObject({ providerId, note: prompt, name: "worker", executionProfile: environmentId || selection !== undefined
          ? { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" }
          : { kind: "provider_default" } });
        expect(body.worktree).toStrictEqual(environmentId ? { kind: "cloud", environmentId } : { kind: "cloud" });
        expect(body.interactionPreference).toBeUndefined();
      }
    } finally { await new Promise((resolve) => backend.server.close(resolve)); }
  });

  it.each([
    [[], "private", prompt],
    [["--provider", "claude"], "private", prompt],
    [["--push"], "public", `${prompt}\n\nPush your changes when you are done.`],
    [["--no-push"], "unknown", `${prompt}\n\nDon't publish your changes: don't push them.`],
  ])("sends the push choice %j as words of the task and says what Dure added", async (flags, repository, note) => {
    const root = temporaryRoot();
    const { profile, socketPath } = managedLocalCatalog(root, ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1",
      "agent_spawn.cloud.v1", "agent_spawn.cloud_claude.v1", "agent_conversation.inspect", "agent_conversation.read.v7"], { backendId: "fixture" });
    const provider = flags[1] ?? "codex";
    const branch = `${provider}/dure-0123456789abcdef0123`;
    let binding;
    const backend = localBackendServer(profile, ({ operation, body }) => {
      if (operation === "agent_conversation.inspect") return { schemaVersion: 1, binding };
      if (operation === "agent_conversation.read") return { schemaVersion: 1, place: { kind: "cloud" }, read: { type: "page", page: {
        binding, liveText: [], pendingRequests: [], activeTurn: null, latestFailure: null, hasMore: false,
        finalCursor: { epoch: binding.timelineEpoch, sequence: 1 },
        rows: [{ cursor: { epoch: binding.timelineEpoch, sequence: 1 }, item: { itemId: "item-1", turnId: null,
          clientMessageId: null, providerMessageId: null, createdAtMs: 1, body: { type: "provider_evidence",
            namespace: "dure", kind: "cloud_push_request", value: { branch, repository } } } }],
      } } };
      const { note: sent, place, name, prepareOnly, ...settings } = body;
      const applied = succeededStructuredReceipt({ ...settings, agentName: name, agentNameSupplied: true,
        projectId: place.projectId, promptDigest: `sha256:${createHash("sha256").update(sent).digest("hex")}` });
      binding = applied.completed.map(({ evidence }) => evidence?.binding).find(Boolean);
      const preview = receipt(applied.plan.request);
      preview.plan = applied.plan;
      return { schemaVersion: 1, receipt: prepareOnly ? preview : applied,
        place: { kind: "project", projectId: place.projectId, path: root },
        conversation: prepareOnly ? null : { conversation: "personal-start", seq: 1 } };
    });
    try {
      await listen(backend.server, socketPath);
      const run = (...more) => runCliAsync(root, ["run", "--cloud", ...flags, "--project", "dure", "--name", "worker",
        "--no-parent", ...more, prompt], { HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery") });
      const result = await run("--json");
      expect(result.status, result.stdout + result.stderr).toBe(0);
      expect(backend.requests.filter(({ operation }) => operation === "agent_spawn.start").map(({ body }) => body.note))
        .toEqual([note, note]);
      const { cloud } = JSON.parse(result.stdout).summary;
      expect(cloud).toMatchObject({ provider, pushRequest: { branch, repository, message: expect.stringContaining(branch) } });
      const text = await run();
      expect(text.status, text.stdout + text.stderr).toBe(0);
      expect(text.stdout).toContain(cloud.pushRequest.message);
    } finally { await new Promise((resolve) => backend.server.close(resolve)); }
  });

  async function withPlaceBackend(destination, check, { git = true } = {}) {
    const root = temporaryRoot();
    const { profile, socketPath } = managedLocalCatalog(root, ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1",
      "agent_spawn.cloud.v1", "agent_spawn.choose_place.v1", "agent_spawn.cloud_choice.v1"], { backendId: "fixture" });
    const worktrees = new Map();
    const backend = localBackendServer(profile, ({ operation, body }) => {
      if (operation === "agent_spawn.choose_place") {
        if (!destination) throw new BackendTransportError("backend_transport_remote_error", { details: { code: "agent_spawn_request_invalid", disposition: "terminal" } });
        const planned = worktrees.get(body.idempotencyKey);
        if (planned) return body.onlyIfChosen && planned.kind === "project_root" ? KEPT_PLACES.ordinary : KEPT_PLACES.repeated;
        return { schemaVersion: 1, destination };
      }
      const { note, place, name = "worker", prepareOnly, baseCommitSha, ...settings } = body;
      const planned = worktrees.get(body.idempotencyKey);
      if (planned && body.worktree && planned.kind !== body.worktree.kind) {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: "agent_spawn_idempotency_conflict", disposition: "terminal" } });
      }
      if (!worktrees.has(body.idempotencyKey)) {
        const branch = worktrees.size === 0 ? "agent/first-1a2b3c4d" : "agent/second-11223344";
        const selected = body.worktree ?? (git ? { kind: "dedicated", branch, ...(baseCommitSha && { base_commit_sha: baseCommitSha }) } : { kind: "project_root" });
        worktrees.set(body.idempotencyKey, selected.kind === "dedicated" ? { ...worktree(), ...selected } : selected);
      }
      settings.worktree = worktrees.get(body.idempotencyKey);
      const applied = succeededStructuredReceipt({ ...settings, agentName: name, agentNameSupplied: true,
        projectId: place.projectId, promptDigest: `sha256:${createHash("sha256").update(note).digest("hex")}` });
      const lease = applied.completed[0].evidence.lease;
      if (lease) lease.directory_name = settings.worktree.branch.split("/").at(-1);
      const preview = receipt(applied.plan.request);
      preview.plan = applied.plan;
      return { schemaVersion: 1, receipt: prepareOnly ? preview : applied,
        place: { kind: "project", projectId: place.projectId, path: root },
        conversation: prepareOnly ? null : { conversation: "personal-start", seq: 1 } };
    });
    try {
      await listen(backend.server, socketPath);
      await check(async (...flags) => {
        const before = backend.requests.length;
        const result = await runCliAsync(root, ["run", ...flags, "--provider", "codex", "--project", "dure",
          "--no-parent", "--json", prompt], { HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery") });
        expect(result.status, result.stdout + result.stderr).toBe(0);
        const sent = backend.requests.slice(before);
        const asked = sent.filter(({ operation }) => operation === "agent_spawn.choose_place");
        const starts = sent.filter(({ operation }) => operation === "agent_spawn.start");
        expect(starts.map(({ body }) => body.prepareOnly)).toEqual([true, false]);
        const lines = result.stderr.split("\n").filter((text) => text.startsWith("Dure chose"));
        return { asked, starts, lines, request: JSON.parse(result.stdout).receipt.plan.request };
      });
    } finally { await new Promise((resolve) => backend.server.close(resolve)); }
  }

  it.each([
    [{ kind: "cloud", environmentId: "org~asenvcfg_qa" }, { kind: "cloud", environmentId: "org~asenvcfg_qa" }, "Dure chose Codex Cloud."],
    [{ kind: "here", why: { reason: "unpublished", files: 1, commits: 0 } }, undefined,
      "Dure chose this computer: 1 changed file isn't pushed, so the cloud wouldn't see it. It works in its own worktree, branch agent/first-1a2b3c4d. It doesn't have your changed files. To work with them, use --here."],
    [undefined, undefined, "Dure chose this computer: Dure couldn't check whether the cloud can run it. It works in its own worktree, branch agent/first-1a2b3c4d."],
  ])("starts once where Dure chose, and says it in one line: %j", async (destination, worktree, line) => {
    await withPlaceBackend(destination, async (run) => {
      const { asked, starts, lines } = await run("--cloud-if-possible", "--name", "worker");
      expect(lines).toEqual([line]);
      expect(asked).toHaveLength(1);
      for (const { body } of starts) {
        expect(body.worktree).toStrictEqual(worktree);
        expect(body.idempotencyKey).toBe(asked[0].body.idempotencyKey);
      }
    });
  });

  it("gets distinct worktrees for consecutive starts here and reuses the first plan on retry", async () => {
    await withPlaceBackend({ kind: "here", why: { reason: "room" } }, async (run) => {
      const first = await run("--cloud-if-possible");
      const second = await run();
      expect(second.asked[0].body.onlyIfChosen).toBe(true);
      expect(second.request.idempotencyKey).not.toBe(first.request.idempotencyKey);
      expect(first.request.worktree.branch).toBe("agent/first-1a2b3c4d");
      expect(second.request.worktree.branch).toBe("agent/second-11223344");
      const retry = await run("--cloud-if-possible", "--idempotency-key", first.request.idempotencyKey);
      expect(retry.request).toEqual(first.request);
      for (const { starts, lines, request } of [first, second, retry]) {
        for (const { body } of starts) {
          expect(body).not.toHaveProperty("worktree");
          expect(body).not.toHaveProperty("name");
        }
        expect(lines).toEqual([expect.stringContaining(`It works in its own worktree, branch ${request.worktree.branch}.`)]);
      }
    });
  });

  it("finds the first start again when no place was named, whether Dure kept it here or not", async () => {
    await withPlaceBackend(KEPT_PLACES.kept.destination, async (run) => {
      const kept = await run("--idempotency-key", "kept");
      const again = await run("--idempotency-key", "kept");
      expect(again.asked[0].body.onlyIfChosen).toBe(true);
      expect(again.request).toEqual(kept.request);
      expect(again.lines).toEqual(["Dure chose this computer, as when this Run was first sent. It works in its own worktree, branch agent/first-1a2b3c4d."]);
    });
    await withPlaceBackend(KEPT_PLACES.ordinary.destination, async (run) => {
      const first = await run("--idempotency-key", "ordinary");
      const again = await run("--idempotency-key", "ordinary");
      for (const { starts, lines } of [first, again]) {
        for (const { body } of starts) expect(body.worktree).toEqual({ kind: "project_root" });
        expect(lines).toEqual([]);
      }
      expect(again.request).toEqual(first.request);
    });
  });

  it("starts from the commit of the folder that keeps the task here", async () => {
    await withPlaceBackend(KEPT_PLACES.folderChanges.destination, async (run) => {
      const { starts, lines, request } = await run();
      for (const { body } of starts) {
        expect(body.baseCommitSha).toBe(KEPT_PLACES.folderCommit);
        expect(body).not.toHaveProperty("worktree");
      }
      expect(request.worktree.base_commit_sha).toBe(KEPT_PLACES.folderCommit);
      expect(lines).toEqual(["Dure chose this computer: 1 changed file and 1 commit aren't pushed, so the cloud wouldn't see them. " +
        "It works in its own worktree from your folder's commit, branch agent/first-1a2b3c4d. It doesn't have your changed files."]);
      for (const flags of [["--here"], ["--worktree", "fix"]]) {
        for (const { body } of (await run(...flags)).starts) expect(body).not.toHaveProperty("baseCommitSha");
      }
    });
  });

  it("accepts an older CLI's project folder plan on retry", async () => {
    await withPlaceBackend({ kind: "here", why: { reason: "room" } }, async (run) => {
      const flags = ["--cloud-if-possible", "--name", "worker", "--idempotency-key", "kept"];
      const first = await run(...flags, "--no-worktree");
      for (const { body } of first.starts) expect(body.worktree).toEqual({ kind: "project_root" });
      const retry = await run(...flags);
      for (const { body } of retry.starts) expect(body).not.toHaveProperty("worktree");
      expect(retry.request).toEqual(first.request);
      expect(retry.lines).toEqual(["Dure chose this computer, as when this Run was first sent."]);
    });
  });

  it("names no branch for a folder without Git", async () => {
    await withPlaceBackend({ kind: "here", why: { reason: "repository" } }, async (run) => {
      const { starts, lines, request } = await run("--cloud-if-possible", "--name", "worker");
      for (const { body } of starts) expect(body).not.toHaveProperty("worktree");
      expect(request.worktree).toEqual({ kind: "project_root" });
      expect(lines).toEqual(["Dure chose this computer: the project isn't a repository on GitHub, where the cloud takes it from."]);
    }, { git: false });
  });

  it.each([
    [{ kind: "cloud" }, { kind: "cloud" }, "Dure chose Codex Cloud."],
    [{ kind: "here", why: { reason: "room" } }, { kind: "dedicated", branch: "agent/fix" },
      "Dure chose this computer: no Codex account that can run this project in the cloud has room. It works in its own worktree, branch agent/fix."],
  ])("uses the worktree name for the agent and only names the branch here: %j", async (destination, expected, line) => {
    await withPlaceBackend(destination, async (run) => {
      const { asked, starts, lines } = await run("--cloud-if-possible", "--worktree", "fix");
      expect(asked).toHaveLength(1);
      expect(lines).toEqual([line]);
      for (const { body } of starts) {
        expect(body.name).toBe("fix");
        expect(body.worktree).toStrictEqual(expected);
      }
    });
  });

  it("never falls back to local when Cloud is unavailable or options conflict", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    for (const [args, message] of [
      [["--cloud"], "Update the backend"],
      [["--env", "scope~asenvcfg_example"], "--env requires --cloud"],
      [["--push"], "--push and --no-push require --cloud"],
      [["--cloud", "--push", "--no-push"], "not both"],
      [["--cloud", "--provider", "antigravity", "--env", "project_a", "--account", "work", "--push"], "for Codex and Claude"],
      [["--cloud", "--env", "https://example.com"], "published environment ID"],
      [["--cloud", "--provider", "claude"], "Update the backend"],
      [["--cloud", "--provider", "claude", "--env", "asenvcfg_demo"], "Omit it for Claude"],
      [["--cloud", "--provider", "antigravity"], "exact remote project ID"],
      [["--cloud", "--provider", "antigravity", "--env", "project_a"], "--account"],
      [["--cloud", "--provider", "antigravity", "--env", "Project A"], "exact remote project ID"],
      [["--cloud", "--provider", "opencode"], "supports Codex and Claude"],
      [["--cloud", "--runtime", "terminal"], "Cloud agents use chat"],
      [["--cloud", "--worktree", "worker"], "Cloud agents use chat"],
      [["--cloud", "--skip-permissions"], "Cloud agents use chat"],
    ]) {
      const result = runCli(root, ["run", "--backend", "remote-a", "--project", "dure", "--no-parent", ...args, prompt],
        { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` });
      expect(result.status, result.stdout + result.stderr).toBe(2);
      expect(result.stderr + result.stdout).toContain(message);
      expect(existsSync(remote.log)).toBe(false);
    }
  });

  it("starts a Run that has no parent with --notify none, and refuses attention before any request (#3523)", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const run = (mode) => runCli(root, ["run", "--backend", "remote-a", "--project", "dure", "--provider", "codex",
      "--no-parent", "--notify", mode, "--json", "hello"],
    { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` });
    const refused = run("attention");
    expect(refused.status).toBe(2);
    expect(refused.stderr).toContain("run_notify_parent_missing");
    expect(existsSync(remote.log)).toBe(false);
    const started = run("none");
    expect(started.status, started.stdout + started.stderr).toBe(0);
    const operations = JSON.parse(readFileSync(remote.log, "utf8")).map(({ request }) => request.operation);
    expect(operations).toContain("agent_spawn.start");
    expect(operations).not.toContain("agent_spawn.child_result_policy.put");
  });

  it.each(["run", "spawn"])("refuses unknown flags before %s contacts the app or backend", async (command) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root, { interactionPreference: "native_cli" });
    const backend = ["--backend", "remote-a"];
    try {
      for (const [args, flag, suggestion] of [
        [["--dry-run", "--project", "dure", ...backend, "--deadline-ms", "10000", "fix it"], "--dry-run"],
        [["-p", "dure", "--worktre", "worker", ...backend, "--json", "fix it"], "--worktre", "--worktree"],
        [[...backend, "--json", "fix it", "--word=value"], "--word=value"],
        [[...backend, "--name=Fix phone", "fix it"], "--name=Fix phone", "--name"],
        [[...backend, "fix", "-x", "it"], "-x"],
        [[...backend, "fix it", "--assigne"], "--assigne"],
        [[...backend, "--agnt", "codex", "fix it"], "--agnt", command === "spawn" ? "--agent" : undefined],
        [[...backend, "--worktre=worker", "--", "fix it"], "--worktre=worker", "--worktree"],
      ]) {
        const result = await runCliAsync(root, [command, ...args], {
          HOME: root, HMUX_DISCOVERY_ROOT: join(root, "hmux"), DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session", HMUX_WORKSPACE_ID: "source-workspace", PATH: `${remote.bin}:${process.env.PATH}`,
        });
        expect(client.requests).toEqual([]);
        expect(existsSync(remote.log)).toBe(false);
        expect(result).toMatchObject({ status: 2, stdout: "" });
        expect(result.stderr).toContain(`Unknown flag ${flag}`);
        if (suggestion) expect(result.stderr).toContain(`Did you mean ${suggestion}?`);
        else expect(result.stderr).not.toContain("Did you mean");
        expect(result.stderr).toContain("after -- or quote it inside the prompt");
      }
    } finally { await client.close(); }
  });

  it.each(["run", "spawn"])("refuses other commands' flags before %s looks up the app or backend", async (command) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root, { interactionPreference: "native_cli" });
    try {
      for (const args of [["--permission-mode", "plan"], ["--cwd", root], ["--wait"], ["--check"], ["--fresh"],
        ["--yes"], ["--title", "--dry-run"], ["-n", "5"]]) {
        const result = await runCliAsync(root, [command, "-p", "dure", "fix it", ...args, "--backend", "remote-a", "--json"], {
          HOME: root, HMUX_DISCOVERY_ROOT: join(root, "hmux"), DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session", HMUX_WORKSPACE_ID: "source-workspace", PATH: `${remote.bin}:${process.env.PATH}`,
        });
        expect(result, args[0]).toMatchObject({ status: 2, stdout: "" });
        expect(result.stderr).toContain(`Unknown flag ${args[0]}.`);
        expect(client.requests).toEqual([]);
        expect(existsSync(remote.log)).toBe(false);
      }
    } finally { await client.close(); }
  });

  it.each([
    ["preview", "--worktre", "--worktree"],
    ["apply", "--plan-toke", "--plan-token"],
    ["apply", "--expected-sequenc", "--expected-sequence"],
    ["status", "--operation-i", "--operation-id"],
  ])("suggests only spawn %s options for %s without prompt advice", (action, typo, suggestion) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(root, ["spawn", action, typo, "value", "--backend", "remote-a", "--json"],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` });
    expect(result).toMatchObject({ status: 2, stdout: "", stderr: `Unknown flag ${typo}. Did you mean ${suggestion}?\n` });
    expect(existsSync(remote.log)).toBe(false);
  });

  it("refuses unknown flags before spawn can reuse an agent", async () => {
    const root = temporaryRoot();
    const client = await installClientControlFixture(root);
    try {
      const result = await runCliAsync(root, ["spawn", "--reuse-session", "-p", "dure", "--name", "worker",
        "-a", "codex", "--window-label", "main", "--dry-run", "fix it"]);
      expect(result.status).toBe(2);
      expect(result.stderr).toContain("Unknown flag --dry-run");
      expect(client.requests).toEqual([]);
    } finally { await client.close(); }
  });

  it.each(["run", "spawn"])("keeps %s prompt text separate from options and their values", (command) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const environment = { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` };
    for (const message of [["--", "hello"], ["hello", "--"]]) {
      const result = runCli(root, [command, ...message, "--json"], environment);
      expect(result.status).toBe(2);
      expect(result.stderr).toBe("--json came after the message; put options before the message or before --\n");
      expect(existsSync(remote.log)).toBe(false);
    }
    for (const flag of ["--worktree", "--help", "-p"]) {
      const result = runCli(root, [command, "--", "fix it", flag, "x"], environment);
      expect(result.status).toBe(2);
      expect(result.stderr).toContain(`${flag} came after the message`);
      expect(existsSync(remote.log)).toBe(false);
    }
    for (const [args, text] of [
      [["use --json here"], "use --json here"],
      [["hello", "--name", "after-text", "--json"], "hello"],
      [["--", "-dash", "--unknown"], "-dash --unknown"],
      [["--", "--worktree", "x"], "--worktree x"],
      [["--", "hello", "--name=Fix phone"], "hello --name=Fix phone"],
      [["--", "--dry-run", "--worktre", "--word=value", "-x"], "--dry-run --worktre --word=value -x"],
      [["--", "preview", "--unknown"], "preview --unknown"],
      [["--dry-run is a flag"], "--dry-run is a flag"],
      [["--dry-run=false should be the default"], "--dry-run=false should be the default"],
      [["-DFOO=1 is needed\nfix it"], "-DFOO=1 is needed\nfix it"],
      [["explain --worktre here"], "explain --worktre here"],
      [["-5"], "-5"],
      [["-"], "--dry-run"],
      command === "spawn"
        ? [["-a", "codex", "--no-worktree", "--prompt", "--dry-run"], "--dry-run"]
        : [["--worktree", "worker", "--setup-command", "--dry-run", "fix it"], "fix it"],
    ]) {
      const result = runCli(root, [command, "--project", "dure", "--provider", "codex", "--backend", "remote-a",
        "--json", ...args], environment, root, "--dry-run");
      expect(result.status, result.stderr).toBe(0);
      const requests = JSON.parse(readFileSync(remote.log, "utf8"));
      const submissions = requests.filter(({ request }) => command === "run"
        ? request.operation === "agent_spawn.start" && request.body.prepareOnly === false
        : request.operation === "agent_spawn.apply");
      expect(submissions).toHaveLength(1);
      expect(submissions[0].request.body[command === "run" ? "note" : "prompt"]).toBe(text);
      rmSync(remote.log);
    }
  });

  it("reports invalid client pane preferences as JSON before any spawn request", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root, { interactionPreference: "future-profile" });
    try {
      const result = await runCliAsync(root, ["run", "--project", "dure", "--provider", "codex", "--idempotency-key", "invalid-preference-1", "--backend", "remote-a", "--json", prompt], {
        DURE_AGENT_SPAWN_LOG: remote.log,
        HMUX_SESSION_ID: "source-session", HMUX_WORKSPACE_ID: "source-workspace",
        PATH: `${remote.bin}:${process.env.PATH}`,
      });
      expect(result.status).toBe(2);
      expect(result.stdout).toBe("");
      expect(JSON.parse(result.stderr)).toMatchObject({ kind: "dure.run.error", error: { code: "client_response_invalid" } });
      expect(existsSync(remote.log)).toBe(false);
    } finally { await client.close(); }
  });

  it.each(["native_cli", null])("uses the connected app preference before creating a new CLI pane (%s)", async (interactionPreference) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root, { interactionPreference });
    try {
      const result = await runCliAsync(root, ["run", "--project", "dure", "--provider", "codex", "--idempotency-key", "preference-run-1", "--backend", "remote-a", "--json", prompt], {
        DURE_AGENT_SPAWN_LOG: remote.log,
        HMUX_SESSION_ID: "source-session", HMUX_WORKSPACE_ID: "source-workspace",
        PATH: `${remote.bin}:${process.env.PATH}`,
      });
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(client.requests.map(({ url }) => url)).toEqual(["/agent/launch-preference", "/hmux/attach"]);
      const observations = JSON.parse(readFileSync(remote.log, "utf8"));
      expect(observations[0].request.body.interactionPreference).toBe(interactionPreference ?? undefined);
      expect(observations.map(({ request }) => request.operation)).toEqual(["agent_spawn.start", "agent_spawn.start"]);
      expect(JSON.parse(result.stdout).presentation.state).toBe("opened");
    } finally { await client.close(); }
  });

  it("resolves explicit and invoking-pane Space targets without backend state", () => {
    const projection = {
      state: "available",
      clientPresentation: clientPresentation([
        {
          id: "space-a",
          name: "Build",
          kind: "desktop",
          panes: [managedPresentationPane()],
        },
      ]),
    };
    const environment = {
      HMUX_SESSION_ID: "source-session",
      HMUX_WORKSPACE_ID: "source-workspace",
    };

    expect(
      resolveRunPresentationTarget({ registry: projection, environment }),
    ).toEqual({
      state: "requested",
      reason: "invoking_pane",
      spaceId: "space-a",
      windowLabel: "main",
      referencePanelId: "agent:source",
    });
    expect(
      resolveRunPresentationTarget({
        registry: { ...projection, state: "partial" },
        environment,
      }),
    ).toMatchObject({ state: "requested", spaceId: "space-a" });
    expect(
      resolveRunPresentationTarget({
        registry: projection,
        environment: {},
        spaceSelector: "Build",
      }),
    ).toEqual({
      state: "requested",
      reason: "explicit_space",
      spaceId: "space-a",
      windowLabel: "main",
    });
    expect(
      resolveRunPresentationTarget({ registry: projection, environment: {} }),
    ).toEqual({ state: "headless", reason: "source_pane_unavailable" });
    // A Space that isn't there names the command that lists them.
    expect(() =>
      resolveRunPresentationTarget({ registry: projection, environment: {}, spaceSelector: "Deploy" }),
    ).toThrow(expect.objectContaining({
      code: "client_space_not_found",
      message: "The requested Space was not found. dure spaces list prints each Space's ID and name.",
    }));

    expect(() =>
      resolveRunPresentationTarget({
        registry: {
          ...projection,
          clientPresentation: {
            ...projection.clientPresentation,
            schemaVersion: 1,
          },
        },
        environment,
      }),
    ).toThrow(expect.objectContaining({ code: "client_source_projection_invalid" }));

    expect(
      resolveRunPresentationTarget({
        registry: {
          state: "available",
          clientPresentation: clientPresentation([
            {
              id: "space-popout",
              name: "Popout",
              kind: "popout",
              panes: [],
            },
          ]),
        },
        environment: {},
        spaceSelector: "space-popout",
      }),
    ).toMatchObject({
      state: "requested",
      spaceId: "space-popout",
      windowLabel: "win-popout-space-popout",
    });
  });

  it("requires an explicit Space when the invoking runtime has two panes", () => {
    const registry = {
      state: "available",
      clientPresentation: clientPresentation([
        {
          id: "space-a",
          name: "A",
          kind: "desktop",
          panes: [managedPresentationPane({ id: "agent:source-a" })],
        },
        {
          id: "space-b",
          name: "B",
          kind: "desktop",
          panes: [managedPresentationPane({ id: "agent:source-b" })],
        },
      ]),
    };

    expect(() =>
      resolveRunPresentationTarget({
        registry,
        environment: {
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
        },
      }),
    ).toThrow("--space");
    expect(
      resolveRunPresentationTarget({
        registry,
        environment: {
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
        },
        spaceSelector: "A",
      }),
    ).toEqual({
      state: "requested",
      reason: "explicit_space",
      spaceId: "space-a",
      windowLabel: "main",
      referencePanelId: "agent:source-a",
    });
  });

  it.each(["--prompt", "--prompt-file"])("previews %s on the selected SSH backend without bootstrapping app state", (option) => {
    const root = temporaryRoot();
    const remote = installRemoteFixture(root);
    const file = join(root, "preview.txt");
    writeFileSync(file, prompt);
    const result = runCli(
      root,
      [
        "spawn",
        "preview",
        "--project",
        "dure",
        "--provider",
        "codex",
        "--name",
        "codex-1",
        "--idempotency-key",
        "spawn-request-1",
        "--no-worktree",
        option,
        option === "--prompt-file" ? file : prompt,
        "--backend",
        "remote-a",
        "--json",
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const report = JSON.parse(result.stdout);
    const observation = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(report).toMatchObject({
      kind: "dure.agent_spawn.preview",
      source: { appDaemonRequired: false, transport: "ssh" },
      receipt: { plan: { request: { worktree: { kind: "project_root" } } } },
    });
    expect(observation.request.operation).toBe("agent_spawn.preview");
    expect(observation.request.body.promptDigest).toBe(promptDigest);
    expect(JSON.stringify(observation)).not.toContain(prompt);
    expect(observation.argv).toContain("remote-a.example.test");
    for (const [name, contents] of Object.entries({
      identity: "private material",
      knownHosts: "remote-a.example.test fixture",
    })) {
      const material = observation.materials[name];
      expect(material.contents).toBe(contents);
      expect(material.path).not.toBe(remote[name]);
      expect(existsSync(material.path)).toBe(false);
      expect(readFileSync(remote[name], "utf8")).toBe(contents);
      expect(result.stdout).not.toContain(material.path);
      expect(result.stdout).not.toContain(contents);
    }
    expect(result.stdout).not.toContain(remote.identity);
    expect(existsSync(join(root, "server.json"))).toBe(false);
    expect(existsSync(join(root, "agents.json"))).toBe(false);
  });

  it("previews the dedicated worktree and account dure run would use", () => {
    const root = temporaryRoot();
    const remote = installAccountRemoteFixture(root);
    const preview = (extra) =>
      runCli(
        root,
        [
          "spawn",
          "preview",
          "--project",
          "dure",
          "--provider",
          "claude",
          "--name",
          "web-ui",
          "--idempotency-key",
          "spawn-request-1",
          "--worktree",
          "web-ui",
          ...extra,
          "--backend",
          "remote-a",
          "--json",
        ],
        {
          DURE_AGENT_SPAWN_LOG: remote.log,
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );

    const pinned = preview(["--base-commit", "a".repeat(40), "--account", "work"]);
    expect(pinned.status, `${pinned.stdout}\n${pinned.stderr}`).toBe(0);
    expect(JSON.parse(readFileSync(remote.log, "utf8")).request.body).toMatchObject({
      worktree: { kind: "dedicated", base_commit_sha: "a".repeat(40), branch: "agent/web-ui" },
      executionProfile: {
        kind: "credential_reference",
        reference_id: "work",
        credential_generation: "generation-2",
      },
    });
    expect(readFileSync(`${remote.log}.operations`, "utf8").trim().split("\n")).toEqual([
      "provider_recovery.get",
      "agent_spawn.preview",
    ]);

    const defaults = preview(["--branch", "feature/web", "--account", "default"]);
    expect(defaults.status, `${defaults.stdout}\n${defaults.stderr}`).toBe(0);
    const body = JSON.parse(readFileSync(remote.log, "utf8")).request.body;
    expect(body.worktree).toEqual({ kind: "dedicated", branch: "feature/web" });
    expect(body.executionProfile).toEqual({ kind: "provider_default" });

    const unknown = preview(["--account", "personal"]);
    expect(unknown.status).toBe(2);
    expect(JSON.parse(unknown.stderr).error).toMatchObject({
      code: "agent_launch_account_unavailable",
      message: expect.stringContaining("Usable accounts: work"),
    });
    expect(readFileSync(`${remote.log}.operations`, "utf8").trim().split("\n").at(-1))
      .toBe("provider_recovery.get");
  });

  it("reports the explicit project deadline when spawn preview cannot resolve a name", async () => {
    const root = temporaryRoot();
    const { socketPath } = managedLocalCatalog(root, ["projects.list", "agent_spawn.preview.v2"], { backendId: "fixture" });
    const operations = [];
    const server = createTcpServer((socket) => {
      socket.once("data", (bytes) => operations.push(JSON.parse(bytes).operation));
    });
    try {
      await listen(server, socketPath);
      const result = await runCliAsync(root, ["spawn", "preview", "--project", "Tools", "--provider", "codex",
        "--name", "codex-1", "--idempotency-key", "spawn-request-1", "--no-worktree", "--no-parent",
        "--deadline-ms", "100", "--json"], { HOME: root, HMUX_DISCOVERY_ROOT: join(root, "hmux") });
      expect(result.status).toBe(2);
      expect(operations).toEqual(["projects.list"]);
      expect(result.stderr).toBe("");
      expect(JSON.parse(result.stdout)).toMatchObject({ action: "preview", limits: { deadlineMs: 100 },
        error: { code: "backend_transport_timeout", profileId: "local" } });
    } finally { await new Promise((resolve) => server.close(resolve)); }
  });

  it("plans a spawn preview on the model and effort dure run would use", () => {
    const root = temporaryRoot();
    const remote = installRemoteFixture(root);
    const result = runCli(
      root,
      ["spawn", "preview", "--project", "dure", "--provider", "codex", "--name", "codex-1",
        "--idempotency-key", "spawn-request-1", "--no-worktree", "--model", "gpt-6-sol",
        "--effort", "xhigh", "--backend", "remote-a", "--json"],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
    );
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(readFileSync(remote.log, "utf8")).request.body)
      .toMatchObject({ model: "gpt-6-sol", effort: "xhigh" });
    expect(JSON.parse(result.stdout).receipt.plan.request)
      .toMatchObject({ model: "gpt-6-sol", effort: "xhigh" });
  });

  it.each([
    ["an invalid worktree name", ["--worktree", "Web UI"]],
    ["an empty account", ["--no-worktree", "--account", ""]],
    ["an empty model", ["--no-worktree", "--model", ""]],
    ["a model that reads as a flag", ["--no-worktree", "--model", "-c"]],
    ["an effort with a context qualifier", ["--no-worktree", "--effort", "high[1m]"]],
  ])("refuses a spawn preview with %s before any backend request", (_label, extra) => {
    const root = temporaryRoot();
    const remote = installAccountRemoteFixture(root);
    const result = runCli(
      root,
      ["spawn", "preview", "--project", "dure", "--provider", "claude", "--name", "web-ui",
        "--idempotency-key", "spawn-request-1", ...extra, "--backend", "remote-a", "--json"],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
    );
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("Usage: dure spawn preview");
    expect(existsSync(`${remote.log}.operations`)).toBe(false);
  });

  it("records the parent dure run would in a spawn preview", () => {
    const root = temporaryRoot();
    const remote = installParentRemoteFixture(root);
    const preview = (extra) =>
      runCli(
        root,
        ["spawn", "preview", "--project", "dure", "--provider", "codex", "--name", "codex-1",
          "--idempotency-key", "spawn-request-1", "--no-worktree", ...extra,
          "--backend", "remote-a", "--json"],
        { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
      );
    const parent = { sessionId: "session-lead", workspaceId: "workspace-lead" };

    const linked = preview(["--parent", parent.sessionId, "--parent-workspace", parent.workspaceId]);
    expect(linked.status, `${linked.stdout}\n${linked.stderr}`).toBe(0);
    const sent = JSON.parse(readFileSync(remote.log, "utf8")).request;
    expect(sent.body.parent).toEqual(parent);
    expect(sent.expected.requiredCapabilities).toContain("agent_spawn.parent_link.v1");
    expect(JSON.parse(linked.stdout).receipt.plan.request.parent).toEqual(parent);

    // The calling pane's Session belongs to this machine, not to an SSH
    // backend, and --no-parent records none.
    for (const [extra, environment] of [
      [[], { HMUX_SESSION_ID: "source-session", HMUX_WORKSPACE_ID: "source-workspace" }],
      [["--no-parent"], {}],
    ]) {
      const result = runCli(
        root,
        ["spawn", "preview", "--project", "dure", "--provider", "codex", "--name", "codex-1",
          "--idempotency-key", "spawn-request-1", "--no-worktree", ...extra,
          "--backend", "remote-a", "--json"],
        { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}`, ...environment },
      );
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(JSON.parse(readFileSync(remote.log, "utf8")).request.body.parent).toBeUndefined();
    }
  });

  it("refuses a spawn preview parent it can't record before any backend request", () => {
    const root = temporaryRoot();
    const remote = installRemoteFixture(root);
    const result = runCli(
      root,
      ["spawn", "preview", "--project", "dure", "--provider", "codex", "--name", "codex-1",
        "--idempotency-key", "spawn-request-1", "--no-worktree",
        "--parent", "session-lead", "--parent-workspace", "workspace-lead",
        "--backend", "remote-a", "--json"],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
    );
    expect(result.status).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("run_parent_unsupported");
    expect(existsSync(remote.log)).toBe(false);
  });

  it.each([
    ["--no-parent with --parent", ["--no-parent", "--parent", "lead"]],
    ["--parent-workspace without --parent", ["--parent-workspace", "workspace-lead"]],
    ["an empty --parent", ["--parent", ""]],
  ])("refuses a spawn preview with %s", (_label, extra) => {
    const root = temporaryRoot();
    const result = runCli(root, ["spawn", "preview", "--project", "dure", "--provider", "codex",
      "--name", "codex-1", "--idempotency-key", "spawn-request-1", "--no-worktree", ...extra]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("Usage: dure spawn preview");
  });

  it.each(["apply", "status"])("refuses parent flags on spawn %s", (action) => {
    const root = temporaryRoot();
    for (const extra of [["--parent", "lead"], ["--no-parent"]]) {
      const result = runCli(root, [
        "spawn",
        action,
        "--operation-id",
        "spawn-0123456789abcdef0123456789abcdef",
        ...extra,
        ...(action === "apply" ? ["--plan-token", `sha256:${"b".repeat(64)}`, "--expected-sequence", "1"] : []),
      ]);
      expect(result.status).toBe(2);
      expect(result.stderr).toBe(`Unknown flag ${extra[0]}.\n`);
    }
  });

  it.each(["apply", "status"])("refuses --account on spawn %s", (action) => {
    const root = temporaryRoot();
    const result = runCli(root, [
      "spawn",
      action,
      "--operation-id",
      "spawn-0123456789abcdef0123456789abcdef",
      "--account",
      "work",
      ...(action === "apply" ? ["--plan-token", `sha256:${"b".repeat(64)}`, "--expected-sequence", "1"] : []),
    ]);
    expect(result.status).toBe(2);
    expect(result.stderr).toBe("Unknown flag --account.\n");
  });

  it("runs one note through start and apply without app-owned state", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(
      root,
      [
        "run",
        "--project",
        "dure",
        "--provider",
        "codex",
        "--idempotency-key",
        "run-request-1",
        "--backend",
        "remote-a",
        "--json",
        prompt,
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const report = JSON.parse(result.stdout);
    const observations = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(report).toMatchObject({
      kind: "dure.agent_spawn.apply",
      complete: true,
      receipt: {
        state: "succeeded",
        plan: {
          request: {
            idempotencyKey: "run-request-1",
            agentName: "check-the-work",
          },
        },
      },
    });
    expect(observations.map(({ request }) => request.operation)).toEqual([
      "agent_spawn.start",
      "agent_spawn.start",
    ]);
    expect(observations[0].request.body.note).toBe(prompt);
    expect(report.receipt.plan.request.promptDigest).toBe(promptDigest);
    expect(observations[1].request.body).toMatchObject({
      schemaVersion: 1,
      idempotencyKey: "run-request-1",
      prepareOnly: false,
      note: prompt,
    });
    expect(result.stdout).not.toContain(prompt);
    expect(existsSync(join(root, "server.json"))).toBe(false);
    expect(existsSync(join(root, "agents.json"))).toBe(false);

    const replay = runCli(
      root,
      [
        "run",
        "--project",
        "dure",
        "--provider",
        "codex",
        "--idempotency-key",
        "run-request-1",
        "--backend",
        "remote-a",
        "--json",
        prompt,
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );
    expect(replay.status, `${replay.stdout}\n${replay.stderr}`).toBe(0);
    const replayedObservations = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(replayedObservations[2].request.body.name).toBe(
      replayedObservations[0].request.body.name,
    );
  });

  it("starts once on the named account and lists the Run when the app answers again", async () => {
    const root = temporaryRoot();
    const { profile, socketPath } = managedLocalCatalog(root, [
      "account_recovery.v1", "agent_spawn.start.v1", "agent_spawn.preview.v2", "agent_spawn.apply", "agent_spawn.presentation_project.v1",
    ], { backendId: "fixture" });
    const applied = succeededNativeReceipt();
    const backend = localBackendServer(profile, ({ operation, body }) => {
      if (operation === "provider_recovery.get") {
        return { schemaVersion: 1, profiles: [{ schemaVersion: 1, providerId: body.providerId,
          referenceId: "work", credentialGeneration: "generation-2" }] };
      }
      if (operation === "agent_spawn.start") {
        const { note, place, name, prepareOnly, ...settings } = body;
        const intent = { ...settings, agentName: name ?? "check-the-work", agentNameSupplied: true,
          projectId: place.projectId, promptDigest: `sha256:${createHash("sha256").update(note).digest("hex")}` };
        const preview = canonicalNativeReceipt(intent);
        preview.plan.request.executionProfile = intent.executionProfile;
        applied.plan = preview.plan;
        const { projectId, rootId, repositoryId } = preview.plan.authority;
        return { schemaVersion: 1, receipt: body.prepareOnly ? preview : applied,
          place: { kind: "project", projectId, path: root },
          conversation: body.prepareOnly ? null : { conversation: "personal-start", seq: 1 },
          presentationProject: { projectId, rootId, repositoryId, root } };
      }
      return { schemaVersion: 1, receipt: applied };
    });
    const agents = [];
    const app = await installClientControlFixture(root, {
      capabilities: ["agent.launch_account_v1", "agent.launch_preference_v1", "agent.run_background_v1"],
      reply({ url, body }) {
        if (url === "/agent/launch-account" || url === "/agent/launch-preference") {
          return { status: 504, body: { ok: false, error: {
            code: "frontend_timeout", deliveryState: "claimed", message: "Dure claimed but did not complete the pane request",
          } } };
        }
        if (url === "/agent/run-background") {
          agents.push(body);
          return { status: 200, body: { ok: true, agent: { agentId: body.agentId, sessionId: body.sessionId } } };
        }
      },
    });
    try {
      await listen(backend.server, socketPath);
      const result = await runCliAsync(root, [
        "run", "--project", "dure", "--provider", "codex", "--account", "work", "--no-parent",
        "--worktree", "codex-1", "--base-commit", "a".repeat(40), "--idempotency-key", "slow-app", "--json", prompt,
      ], { HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery"),
        HMUX_SESSION_ID: "source-session", HMUX_WORKSPACE_ID: "source-workspace" });
      expect(result.status, result.stdout + result.stderr).toBe(0);
      const { summary, registration } = JSON.parse(result.stdout);
      expect(summary).toMatchObject({ state: "succeeded", presentation: "opened" });
      expect(registration.state).toBe("registered");
      expect(backend.requests.map(({ operation }) => operation)).toEqual([
        "provider_recovery.get", "agent_spawn.start", "agent_spawn.start",
      ]);
      const executionProfile = { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" };
      expect(backend.requests[1].body).toMatchObject({ executionProfile, interactionPreference: "native_cli" });
      expect(app.requests.map(({ url }) => url)).toEqual([
        "/agent/launch-account", "/agent/launch-preference", "/agent/run-background", "/hmux/attach",
      ]);
      expect(agents).toMatchObject([{ agentId: summary.agentId, sessionId: summary.sessionId, executionProfile }]);
    } finally {
      await app.close();
      await new Promise((resolve) => backend.server.close(resolve));
    }
  });

  // #908: a running app whose listener closed every connection stopped each
  // scheduled headless Run before anything started.
  it("starts a headless Run on a backend-registered account when the app cannot be reached", async () => {
    const root = temporaryRoot();
    const remote = installAccountRemoteFixture(root, installRunRemoteFixture);
    const app = await installUnreachableAppFixture(root, ["agent.launch_account_v1"]);
    try {
      const result = await runCliAsync(
        root,
        ["run", "--project", "dure", "--provider", "codex", "--account", "work",
          "--idempotency-key", "run-unreachable-app-1", "--backend", "remote-a", "--json", prompt],
        { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
      );

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({
        summary: { state: "succeeded", presentation: "headless" },
        receipt: {
          state: "succeeded",
          plan: {
            request: {
              executionProfile: {
                kind: "credential_reference",
                reference_id: "work",
                credential_generation: "generation-2",
              },
            },
          },
        },
        presentation: { state: "headless", reason: "source_pane_unavailable" },
      });
      expect(readFileSync(`${remote.log}.operations`, "utf8").trim().split("\n")).toEqual([
        "provider_recovery.get",
        "agent_spawn.start",
        "agent_spawn.start",
      ]);
      expect(app.connections()).toBe(1);
    } finally {
      await app.close();
    }
  });

  it("runs one dedicated worktree through the same durable spawn operation", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(
      root,
      [
        "run",
        "--project",
        "dure",
        "--provider",
        "codex",
        "--worktree",
        "feature-x",
        "--setup-command",
        "pnpm install",
        "--idempotency-key",
        "run-worktree-1",
        "--backend",
        "remote-a",
        "--json",
        prompt,
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const observations = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(observations[0].request.body.worktree).toEqual({
      kind: "dedicated",
      branch: "agent/feature-x",
    });
    expect(observations[0].request.body.setupCommand).toBe("pnpm install");
    const report = JSON.parse(result.stdout);
    expect(report).toMatchObject({
      receipt: {
        state: "succeeded",
        plan: {
          request: {
            agentName: "feature-x",
            worktree: {
              kind: "dedicated",
              base_commit_sha: "a".repeat(40),
              branch: "agent/feature-x",
            },
          },
        },
      },
    });
    expect(report.receipt.completed[0].evidence).toMatchObject({
      disposition: "created_dure_owned",
      lease: {
        directory_name: "feature-x",
        retirement_id:
          "workspace-retire:workspace-0123456789abcdef0123456789abcdef",
      },
    });
    expect(report.receipt.completed[1].inputs.setup_command).toBe(
      "pnpm install",
    );

    const explicitRoot = temporaryRoot();
    const explicitRemote = installRunRemoteFixture(explicitRoot);
    const explicitBase = "c".repeat(40);
    const explicit = runCli(
      explicitRoot,
      [
        "run",
        "--project",
        "dure",
        "--provider",
        "codex",
        "--worktree",
        "feature-y",
        "--base-commit",
        explicitBase,
        "--branch",
        "agent/custom-feature-y",
        "--idempotency-key",
        "run-worktree-2",
        "--backend",
        "remote-a",
        "--json",
        prompt,
      ],
      {
        DURE_AGENT_SPAWN_LOG: explicitRemote.log,
        PATH: `${explicitRemote.bin}:${process.env.PATH}`,
      },
    );

    expect(explicit.status, `${explicit.stdout}\n${explicit.stderr}`).toBe(0);
    const explicitObservations = JSON.parse(
      readFileSync(explicitRemote.log, "utf8"),
    );
    expect(explicitObservations[0].request.body.worktree).toEqual({
      kind: "dedicated",
      base_commit_sha: explicitBase,
      branch: "agent/custom-feature-y",
    });
  });

  it.each([
    {
      label: "skip permissions",
      flags: ["--skip-permissions"],
      permissionOverride: "bypass_approvals",
      permissionMode: "skip_permissions",
    },
    {
      label: "auto edit",
      flags: ["--permission-override", "auto_edit"],
      permissionOverride: "auto_edit",
      permissionMode: "auto_edit",
    },
  ])("carries $label through the canonical run request", ({
    flags,
    permissionOverride,
    permissionMode,
  }) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(
      root,
      [
        "run",
        "--project",
        "dure",
        "--provider",
        "codex",
        ...flags,
        "--idempotency-key",
        "run-skip-permissions-1",
        "--backend",
        "remote-a",
        "--json",
        prompt,
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const observations = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(observations[0].request.body).not.toHaveProperty("permissionMode");
    expect(observations[0].request.body.permissionOverride).toBe(permissionOverride);
    expect(JSON.parse(result.stdout)).toMatchObject({
      receipt: {
        plan: { request: { permissionMode } },
      },
    });
  });

  it.each([
    ["without an outbox", [], true, true],
    ["with --no-parent", ["--no-parent"], true, true],
    ["on an older backend", ["--no-parent"], false, true],
    ["with a rejected ID", [], true, false],
    ["with a rejected ID and --no-parent", ["--no-parent"], true, false],
  ])("sends only the known agent origin across SSH %s", async (_why, flags, accepts, known) => {
    const root = temporaryRoot();
    const origin = "agent_spawn.started_by_agent.v1";
    const { profile, socketPath } = managedLocalCatalog(root, ["client_link.v1"]);
    const remote = installRunRemoteFixture(root, accepts ? [origin] : []);
    const catalog = join(root, "backend-profiles.json");
    const profiles = JSON.parse(readFileSync(catalog, "utf8"));
    profiles.profiles.push({ ...profile, default: false });
    writeFileSync(catalog, JSON.stringify(profiles));
    const local = localBackendServer(profile, () => {
      if (!known) throw new BackendTransportError("backend_transport_remote_error",
        { details: { code: "client_link_agent_unknown", disposition: "terminal" } });
      return { schemaVersion: 1, clientId: "computer-0123456789", agentId: "agent-on-this-computer" };
    });
    let result;
    await listen(local.server, socketPath);
    try {
      result = await runCliAsync(root, ["run", "--project", "dure", "--provider", "codex", ...flags,
        "--backend", "remote-a", "--json", prompt], {
        HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery"), DURE_AGENT_ID: "agent-on-this-computer",
        DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}`,
      });
    } finally {
      await new Promise((resolve) => local.server.close(resolve));
    }
    expect(result.status, result.stdout + result.stderr).toBe(0);
    expect(local.requests.map(({ operation }) => operation)).toEqual(["client_link.client"]);
    const calls = JSON.parse(readFileSync(remote.log, "utf8")).map(({ request }) => request);
    expect(calls.map(({ body }) => body.prepareOnly)).toEqual([true, false]);
    for (const { body, expected } of calls) {
      expect(expected.requiredCapabilities.includes(origin)).toBe(accepts && known);
      if (accepts && known) expect(body.startedByAgent).toBe(true);
      else expect(body).not.toHaveProperty("startedByAgent");
      expect(body.parentClient ?? body.parent ?? body.parentClaim ?? body.parentAgent).toBeUndefined();
      expect(JSON.stringify(body)).not.toContain("agent-on-this-computer");
    }
    if (!known) expect(JSON.parse(result.stdout).conversation).toEqual({ conversation: "personal-start", seq: 1 });
    if (!known || flags.includes("--no-parent")) expect(result.stderr).not.toContain("dure wait");
    else expect(result.stderr).toContain("dure wait");
  });

  it("starts an inbox-only Run in a terminal session and reports the choice", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const run = (extra) => runCli(
      root,
      ["run", "--project", "dure", "--provider", "codex", ...extra,
        "--idempotency-key", "run-inbox-1", "--backend", "remote-a", "--json", prompt],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
    );

    const result = run(["--send-delivery", "inbox"]);
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const [preview] = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(preview.request.body).toMatchObject({ sendDelivery: "inbox", interactionPreference: "native_cli" });
    expect(preview.request.expected.requiredCapabilities).toContain("agent_spawn.start.v1");
    expect(JSON.parse(result.stdout).summary).toMatchObject({ sendDelivery: "inbox", interactionProfile: "native_cli" });

    // An inbox needs a terminal session, and only known deliveries exist.
    rmSync(remote.log);
    for (const extra of [["--send-delivery", "inbox", "--runtime", "chat"], ["--send-delivery", "terminal"],
      ["--send-delivery", ""]]) {
      const refused = run(extra);
      expect(refused.status).not.toBe(0);
      expect(refused.stderr).toContain("--send-delivery");
      expect(refused.stderr).not.toContain("Usage:");
    }
    expect(existsSync(remote.log)).toBe(false);
  });

  it("refuses an inbox-only Run of a provider without Dure's inbox before anything starts", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const run = (provider, environment = {}) => runCli(
      root,
      ["run", "--project", "dure", "--provider", provider, "--send-delivery", "inbox",
        "--idempotency-key", `run-inbox-${provider}`, "--backend", "remote-a", "--json", prompt],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}`, ...environment },
    );
    for (const provider of ["gemini", "opencode"]) {
      const refused = run(provider);
      expect(refused.status).toBe(2);
      const { error } = JSON.parse(refused.stdout);
      expect(error).toMatchObject({ code: "run_send_delivery_unsupported", disposition: "terminal" });
      expect(error.message).toBe(
        "--send-delivery inbox needs a provider with Dure's durable inbox (--provider claude, codex, antigravity, cursor). " +
          `${provider} has none, so dure send could never reach this agent. ` +
          "Start it without --send-delivery, or with one of those providers. Nothing was started.",
      );
    }
    expect(existsSync(remote.log)).toBe(false);
    // agy has one only from a backend whose launcher opens it.
    const older = run("antigravity", { DURE_AGENT_SPAWN_FIXTURE_RELEASE: "0.2.138" });
    expect(older.status).toBe(2);
    expect(JSON.parse(older.stdout).error).toMatchObject({
      code: "run_send_delivery_unsupported",
      message: expect.stringContaining("Backend remote-a runs Dure 0.2.138."),
    });
    expect(existsSync(remote.log)).toBe(false);
  });

  it("starts an inbox-only agy Run on a backend whose launcher opens the inbox", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    // The fixture plans only Codex, so the Run goes as far as the backend's plan.
    runCli(
      root,
      ["run", "--project", "dure", "--provider", "antigravity", "--send-delivery", "inbox",
        "--idempotency-key", "run-inbox-agy", "--backend", "remote-a", "--json", prompt],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}`,
        DURE_AGENT_SPAWN_FIXTURE_RELEASE: "0.2.139" },
    );
    const [preview] = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(preview.request.operation).toBe("agent_spawn.start");
    expect(preview.request.body).toMatchObject({ providerId: "antigravity", sendDelivery: "inbox",
      interactionPreference: "native_cli" });
  });

  it("lets the backend name a Run unless the caller gives a name", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const profilesPath = join(root, "backend-profiles.json");
    const profiles = JSON.parse(readFileSync(profilesPath, "utf8"));
    profiles.profiles[0].expected.capabilities.push("agent_spawn.agent_name_supplied.v1");
    writeFileSync(profilesPath, JSON.stringify(profiles), { mode: 0o600 });
    const ssh = join(remote.bin, "ssh");
    writeFileSync(ssh, readFileSync(ssh, "utf8").replace(
      '"agent_spawn.send_delivery.v1",',
      '"agent_spawn.send_delivery.v1",\n      "agent_spawn.agent_name_supplied.v1",',
    ));
    const run = (extra, key) => {
      rmSync(remote.log, { force: true });
      const result = runCli(
        root,
        ["run", "--project", "dure", "--provider", "codex", ...extra,
          "--idempotency-key", key, "--backend", "remote-a", "--json", prompt],
        { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
      );
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      return JSON.parse(readFileSync(remote.log, "utf8"))[0].request;
    };

    for (const [extra, agentName] of [[["--name", "lead-auth"], "lead-auth"],
      [["--worktree", "lead-auth"], "lead-auth"]]) {
      const preview = run(extra, "run-named-1");
      expect(preview.body).toMatchObject({ name: agentName });
      expect(preview.expected.requiredCapabilities).toContain("agent_spawn.start.v1");
    }
    const madeUp = run([], "run-made-up-1");
    expect(madeUp.body).not.toHaveProperty("name");
    expect(madeUp.body).not.toHaveProperty("agentNameSupplied");
  });

  it("starts a Run on the given model and effort instead of the provider's configured ones", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const run = (extra, key) => {
      rmSync(remote.log, { force: true });
      const result = runCli(
        root,
        ["run", "--project", "dure", "--provider", "codex", ...extra,
          "--idempotency-key", key, "--backend", "remote-a", "--json", prompt],
        { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
      );
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      return { preview: JSON.parse(readFileSync(remote.log, "utf8"))[0].request.body, output: JSON.parse(result.stdout) };
    };

    const selected = run(["--name", "migration-review", "--model", "gpt-6-sol", "--effort", "high"], "run-model-1");
    expect(selected.preview).toMatchObject({ name: "migration-review", model: "gpt-6-sol", effort: "high" });
    expect(selected.output.summary.state).toBe("succeeded");
    expect(selected.output.receipt.plan.request).toMatchObject({ model: "gpt-6-sol", effort: "high" });
    const modelOnly = run(["--model", "gpt-6-sol"], "run-model-2");
    expect(modelOnly.preview.model).toBe("gpt-6-sol");
    expect(modelOnly.preview).not.toHaveProperty("effort");
    const configured = run([], "run-model-3");
    expect(configured.preview).not.toHaveProperty("model");
    expect(configured.preview).not.toHaveProperty("effort");
  });

  it("refuses a model or effort no provider can be passed, and one where no Run is planned", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const env = { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` };
    const run = ["run", "--project", "dure", "--provider", "codex", "--backend", "remote-a"];
    for (const args of [
      [...run, "--model", "", prompt],
      [...run, "--model", "gpt 5", prompt],
      [...run, "--effort", "", prompt],
      [...run, "--effort", "provider/high", prompt],
      ["spawn", "status", "--operation-id", "spawn-0123456789abcdef0123456789abcdef", "--model", "gpt-6-sol"],
      ["spawn", "apply", "--operation-id", "spawn-0123456789abcdef0123456789abcdef", "--plan-token",
        `sha256:${"b".repeat(64)}`, "--expected-sequence", "1", "--effort", "high"],
      ["spawn", "--reuse", "--project", "dure", "--name", "codex-1", "--model", "gpt-6-sol"],
    ]) {
      const result = runCli(root, args, env);
      const planned = args[1] === "status" || args[1] === "apply";
      expect(result.status, args.join(" ")).toBe(planned ? 2 : 1);
      const flag = args.find((arg) => arg === "--model" || arg === "--effort");
      expect(result.stderr).toContain(planned ? `Unknown flag ${flag}.` : args[1] === "--reuse" ? `it takes no ${flag}.` : `${flag} takes `);
      expect(result.stderr).not.toContain("Usage:");
    }
    expect(existsSync(remote.log)).toBe(false);
  });

  it("leaves the send delivery to dure run, never a lower-level spawn command", () => {
    const root = temporaryRoot();
    for (const args of [
      ["spawn", "preview", "--project", "dure", "--provider", "codex", "--name", "codex-1",
        "--idempotency-key", "spawn-request-1", "--no-worktree", "--send-delivery", "inbox"],
      ["spawn", "status", "--operation-id", "spawn-0123456789abcdef0123456789abcdef", "--send-delivery", "inbox"],
      ["spawn", "--reuse", "--project", "dure", "--name", "codex-1", "--send-delivery", "inbox"],
    ]) {
      const result = runCli(root, args);
      const reuse = args[1] === "--reuse";
      expect(result.status, args.join(" ")).toBe(reuse ? 1 : 2);
      expect(result.stderr).toContain(reuse ? "it takes no --send-delivery." : "Unknown flag --send-delivery.");
    }
  });

  it.each([
    ["run", []], ["run", [""]], ["spawn", []], ["spawn", [""]],
  ])("never generates a fresh retry key for %s with --idempotency-key %j", (command, value) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(root, [command, "--project", "dure", "--provider", "codex", "--backend", "remote-a",
      prompt, "--idempotency-key", ...value], {
      HOME: root, HMUX_DISCOVERY_ROOT: join(root, "hmux"), DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}`,
    });
    expect(result.status, result.stderr).toBe(2);
    expect(result.stderr).toContain("--idempotency-key");
    expect(result.stderr).not.toContain("Retry key:");
    expect(existsSync(remote.log)).toBe(false);
  });

  it("rejects empty dedicated overrides before contacting the backend", () => {
    for (const override of [
      ["--base-commit", ""],
      ["--branch", ""],
    ]) {
      const root = temporaryRoot();
      const remote = installRunRemoteFixture(root);
      const result = runCli(
        root,
        [
          "run",
          "--project",
          "dure",
          "--provider",
          "codex",
          "--worktree",
          "feature-x",
          "--backend",
          "remote-a",
          "--json",
          ...override,
          prompt,
        ],
        {
          DURE_AGENT_SPAWN_LOG: remote.log,
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );

      expect(result.status).toBe(1);
      expect(existsSync(remote.log)).toBe(false);
    }
  });

  it("uses an explicit path or cwd as the backend-owned project selector", () => {
    for (const explicitPath of [true, false]) {
      const root = temporaryRoot();
      const remote = installRunRemoteFixture(root);
      const selectorPath = join(root, "catalog-project");
      mkdirSync(selectorPath);
      const args = [
        "run",
        "--provider",
        "codex",
        "--idempotency-key",
        explicitPath ? "run-path-request-1" : "run-cwd-request-1",
        "--backend",
        "remote-a",
        "--json",
        ...(explicitPath ? ["--path", selectorPath] : []),
        prompt,
      ];
      const result = runCli(
        root,
        args,
        {
          DURE_AGENT_SPAWN_LOG: remote.log,
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
        selectorPath,
      );

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      const report = JSON.parse(result.stdout);
      const observations = JSON.parse(readFileSync(remote.log, "utf8"));
      expect(observations[0].request.body).toMatchObject({
        place: { kind: explicitPath ? "registered_path" : "current_directory", path: explicitPath ? selectorPath : realpathSync(selectorPath) },
      });
      expect(observations[0].request.body).not.toHaveProperty("projectId");
      expect(report.receipt.plan).toMatchObject({
        authority: { projectId: "dure" },
        request: { projectId: "dure" },
      });
      expect(JSON.stringify(report)).not.toContain(selectorPath);
    }
  });

  it("rejects project and path together before backend transport", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(
      root,
      [
        "run",
        "--project",
        "dure",
        "--path",
        "/remote/dure",
        "--backend",
        "remote-a",
        "--json",
        prompt,
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status).not.toBe(0);
    expect(result.stderr).toBe("--project and --path both select the project: give one.\nThe options: dure run --help\n");
    expect(existsSync(remote.log)).toBe(false);
  });

  it.each([
    ["run", "goal file.md", true],
    ["run", "-", false],
    ["spawn", "-", false],
  ])("reads a %s brief from --prompt-file %s without exposing it in the receipt", (command, source, lead) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const brief = "검토해 줘\n--help --json\n";
    if (source !== "-") writeFileSync(join(root, source), brief);
    const result = runCli(root, [
      command, "--project", "dure", "--provider", "codex", "--backend", "remote-a",
      "--idempotency-key", "file-run-1", "--json", ...(lead ? ["--lead"] : []), "--prompt-file", source,
    ], { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` }, root, source === "-" ? brief : undefined);
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const sent = lead ? leadRunPrompt(brief) : brief;
    const calls = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(calls.at(-1).request.body[command === "run" ? "note" : "prompt"]).toBe(sent);
    expect(JSON.parse(result.stdout).receipt.plan.request.promptDigest)
      .toBe(`sha256:${createHash("sha256").update(sent).digest("hex")}`);
    expect(result.stdout + result.stderr + JSON.stringify(calls.map(({ argv }) => argv))).not.toContain("검토해 줘");
  });

  it.each([["--", "-"], ["--prompt-file", "-"]])("keeps a literal dash as prompt text with %s", (flag, value) => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(root, [
      "run", "--project", "dure", "--provider", "codex", "--backend", "remote-a", "--json", flag, value,
    ], { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` }, root,
    flag === "--prompt-file" ? "-" : "this input must be ignored");
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(readFileSync(remote.log, "utf8")).at(-1).request.body.note).toBe("-");
  });

  it("sends the composed lead brief, not the bare goal, with --lead and never serializes it", async () => {
    // The brief is composed in cmdRun from the positional goal; what proves
    // it reached the Run is the backend's view: the start note and the
    // apply prompt are those of leadRunPrompt(goal). The receipt stays free
    // of prompt text either way.
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const goal = "close the three open onboarding issues";
    const result = await runCliAsync(
      root,
      ["run", "--lead", "--project", "dure", "--provider", "codex", "--idempotency-key", "lead-run-1", "--backend", "remote-a", "--json", goal],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const composed = leadRunPrompt(goal);
    expect(composed).not.toBe(goal);
    const observations = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(observations.map(({ request }) => request.operation)).toEqual(["agent_spawn.start", "agent_spawn.start"]);
    expect(observations[0].request.body.note).toBe(composed);
    expect(JSON.parse(result.stdout).receipt.plan.request.promptDigest).toBe(`sha256:${createHash("sha256").update(composed).digest("hex")}`);
    expect(observations[1].request.body.note).toBe(composed);
    expect(JSON.parse(result.stdout)).toMatchObject({
      receipt: { state: "succeeded", plan: { request: { providerId: "codex" } } },
      presentation: { state: "headless" },
    });
    for (const text of [goal, "dure skills get dure-lead"]) expect(result.stdout).not.toContain(text);
  });

  it("sends the review merge policy inside the lead brief with --lead --merge-policy review", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const goal = "close the three open onboarding issues";
    const result = await runCliAsync(
      root,
      ["run", "--lead", "--merge-policy", "review", "--project", "dure", "--provider", "codex", "--idempotency-key", "lead-run-review-1", "--backend", "remote-a", "--json", goal],
      { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const composed = leadRunPrompt(goal, { mergePolicy: "review" });
    expect(composed).not.toBe(leadRunPrompt(goal));
    const observations = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(observations[0].request.body.note).toBe(composed);
    expect(JSON.parse(result.stdout).receipt.plan.request.promptDigest).toBe(`sha256:${createHash("sha256").update(composed).digest("hex")}`);
    expect(observations[1].request.body.note).toBe(composed);
    expect(result.stdout).not.toContain("Merge policy");
  });

  it("says how long a refused prompt is, as text and as JSON, and starts nothing", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const env = { DURE_AGENT_SPAWN_LOG: remote.log, PATH: `${remote.bin}:${process.env.PATH}` };
    const run = ["run", "--project", "dure", "--provider", "codex",
      "--idempotency-key", "long-prompt-1", "--backend", "remote-a", "x".repeat(16_508)];

    const text = runCli(root, run, env);
    expect(text.status, `${text.stdout}\n${text.stderr}`).toBe(2);
    expect(text.stdout).toContain("The prompt has 16,508 bytes; at most 16,384 fit. Nothing was started.");

    const json = runCli(root, [run[0], "--json", ...run.slice(1)], env);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(2);
    expect(JSON.parse(json.stdout)).toMatchObject({
      kind: "dure.agent_spawn.error",
      error: { code: "agent_spawn_request_invalid", reasonCode: "prompt_too_long",
        details: { promptBytes: 16_508, maxPromptBytes: 16_384 } },
    });
    expect(existsSync(remote.log)).toBe(false);
  });

  it("shows run help without selecting a backend or creating an operation", () => {
    const root = temporaryRoot();

    const result = runCli(root, ["run", "--help"]);

    for (const flag of ["--help", "-h"]) {
      const help = runCli(root, ["run", "--dry-run", flag]);
      expect(help).toMatchObject({ status: 0, stdout: result.stdout, stderr: "" });
    }
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toContain("dure run");
    expect(result.stdout).toContain("--space");
    expect(result.stdout).toContain("With --parent, the new agent belongs to that parent and sends its answers there, outside your conversation.");
    expect(result.stdout).toContain("A prompt holds at most 16,384 bytes (16 KiB)");
    expect(result.stdout).toContain("--deadline-ms");
    expect(result.stdout).toContain("15 seconds");
    expect(result.stdout).toContain("profile's deadlineMs (10 seconds by default) still caps the launch");
    expect(result.stdout).toContain("Unknown flags");
    expect(existsSync(join(root, "backend-profiles.json"))).toBe(false);
    expect(existsSync(join(root, "backend"))).toBe(false);
  });

  it("opens a --project run by the backend's canonical root beside the invoking pane", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root);
    try {
      const result = await runCliAsync(
        root,
        [
          "run",
          "--project",
          "dure",
          "--provider",
          "codex",
          "--idempotency-key",
          "run-presented-1",
          "--backend",
          "remote-a",
          "--json",
          prompt,
        ],
        {
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({
        kind: "dure.agent_spawn.apply",
        receipt: { state: "succeeded" },
        presentation: {
          state: "opened",
          pane: {
            spaceId: "space-source",
            panelId: "agent:agent-0123456789abcdef0123456789abcdef",
          },
        },
      });
      expect(JSON.parse(result.stdout).place).toEqual({ kind: "project", projectId: "dure", path: "/remote/dure" });
      expect(client.requests).toEqual([
        expect.objectContaining({
          method: "POST",
          url: "/hmux/attach",
          authorization: "Bearer client-control-token",
          body: expect.objectContaining({
            runtime: "hmux_managed_v1",
            backendProfileId: "remote-a",
            source: "ssh",
            hostId: "remote-a",
            projectId: "dure",
            projectPath: "/remote/dure",
            spaceId: "space-source",
            windowLabel: "main",
            referencePanelId: "agent:source",
            sessionId: "session-0123456789abcdef0123456789abcdef",
            workspaceId: "workspace-0123456789abcdef0123456789abcdef",
            generation: {
              runnerPrincipal: "runner-principal-1",
              runnerInstance: "runner-instance-1",
              channelEpoch: "1",
              hostInstanceId: "host-instance-1",
              terminalEpoch: "terminal-epoch-1",
            },
          }),
        }),
      ]);
      const backendRequests = JSON.parse(readFileSync(remote.log, "utf8"));
      expect(backendRequests[0].request).toMatchObject({
        operation: "agent_spawn.start",
        body: { place: { kind: "project", projectId: "dure" }, prepareOnly: true },
        expected: {
          requiredCapabilities: ["agent_spawn.start.v1"],
        },
      });
      expect(
        backendRequests.map(
          ({ request }) => request.operation,
        ),
      ).toEqual(["agent_spawn.start", "agent_spawn.start"]);
    } finally {
      await client.close();
    }
  });

  it("opens a committed runtime even when prompt delivery is uncertain", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root);
    try {
      const result = await runCliAsync(
        root,
        [
          "run",
          "--project",
          "dure",
          "--provider",
          "codex",
          "--idempotency-key",
          "run-presented-uncertain-1",
          "--backend",
          "remote-a",
          "--json",
          prompt,
        ],
        {
          DURE_AGENT_SPAWN_FIXTURE_APPLY_STATE: "prompt_delivery_uncertain",
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(1);
      expect(JSON.parse(result.stdout)).toMatchObject({
        kind: "dure.agent_spawn.apply",
        receipt: { state: "prompt_delivery_uncertain" },
        presentation: {
          state: "opened",
          pane: {
            spaceId: "space-source",
            panelId: "agent:agent-0123456789abcdef0123456789abcdef",
          },
        },
      });
      expect(client.requests).toHaveLength(1);
    } finally {
      await client.close();
    }
  });

  it("leads a Run stopped at Codex's sign-in screen with the login gate", async () => {
    // #583: an account whose login expired opened a pane on Codex's sign-in
    // screen, and the receipt head said only prompt_delivery_uncertain.
    const run = async (json) => {
      const root = temporaryRoot();
      const remote = installRunRemoteFixture(root);
      const client = await installClientControlFixture(root);
      try {
        return await runCliAsync(
          root,
          ["run", "--project", "dure", "--provider", "codex", "--idempotency-key",
            "run-login-gated-1", "--backend", "remote-a", ...(json ? ["--json"] : []), prompt],
          {
            DURE_AGENT_SPAWN_FIXTURE_APPLY_STATE: "prompt_delivery_uncertain",
            DURE_AGENT_SPAWN_FIXTURE_STARTUP_GATE: "login",
            DURE_AGENT_SPAWN_LOG: remote.log,
            HMUX_SESSION_ID: "source-session",
            HMUX_WORKSPACE_ID: "source-workspace",
            PATH: `${remote.bin}:${process.env.PATH}`,
          },
        );
      } finally {
        await client.close();
      }
    };

    const json = await run(true);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(4);
    const report = JSON.parse(json.stdout);
    expect(Object.keys(report)[0]).toBe("summary");
    expect(report.summary).toMatchObject({
      state: "prompt_delivery_uncertain",
      startupGate: "login",
      presentation: "opened",
    });
    expect(report.receipt.recovery).toMatchObject({
      kind: "do_not_replay_prompt",
      error_code: "agent_spawn_prompt_behind_login",
    });

    // Its pane is open, and the brief rode the launch command (#3181).
    const advice = "The agent was started, but was not working yet. The agent's account is not signed in, and only a person signs it in. Its pane is open in " +
      "the app.\nOnce they're past it, the agent starts on the task by itself: do not send the task again.";
    expect(report.summary.error.message).toBe(advice);

    const text = await run(false);
    expect(text.status, `${text.stdout}\n${text.stderr}`).toBe(4);
    expect(text.stdout).toContain("state\tprompt_delivery_uncertain");
    expect(text.stdout).toContain("startup_gate\tlogin");
    expect(text.stdout).toContain("detail\tCodex is showing its sign-in screen");
    expect(text.stdout).toContain(`\n${advice}\npane\t`);
  });

  it("says how to show a person a headless worker waiting at its folder question (#3181)", async () => {
    const run = (json) => {
      const root = temporaryRoot();
      const remote = installRunRemoteFixture(root);
      return runCliAsync(
        root,
        ["run", prompt, "--project", "dure", "--provider", "codex", "--idempotency-key",
          "run-trust-headless-1", "--backend", "remote-a", ...(json ? ["--json"] : [])],
        {
          DURE_AGENT_SPAWN_FIXTURE_APPLY_STATE: "prompt_delivery_uncertain",
          DURE_AGENT_SPAWN_FIXTURE_STARTUP_GATE: "workspace_trust",
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "",
          HMUX_WORKSPACE_ID: "",
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );
    };

    const json = await run(true);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(4);
    const { summary } = JSON.parse(json.stdout);
    expect(summary).toMatchObject({ state: "prompt_delivery_uncertain", startupGate: "workspace_trust",
      presentation: "headless" });
    const advice = "The agent was started, but was not working yet. Dure didn't ask the person about this folder, so the agent asks in its own terminal, and only they decide that. " +
      `Show it to them with dure runs open ${summary.agentId} --space SPACE --backend remote-a in the app.\n` +
      "Once they're past it, the agent starts on the task by itself: do not send the task again.";
    expect(summary.error.message).toBe(advice);

    const text = await run(false);
    expect(text.status, `${text.stdout}\n${text.stderr}`).toBe(4);
    expect(text.stdout).toContain(`\n${advice}\npane\theadless`);
  });

  it("names the login gate a typed brief met after the launch", async () => {
    // #865: Claude takes its typed brief, then ends that turn at sign-in, so
    // only the prompt delivery records the gate.
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root);
    try {
      const result = await runCliAsync(
        root,
        ["run", "--project", "dure", "--provider", "codex", "--idempotency-key",
          "run-login-after-prompt-1", "--backend", "remote-a", "--json", prompt],
        {
          DURE_AGENT_SPAWN_FIXTURE_APPLY_STATE: "prompt_delivery_uncertain",
          DURE_AGENT_SPAWN_FIXTURE_STARTUP_GATE: "login",
          DURE_AGENT_SPAWN_FIXTURE_GATE_AFTER_PROMPT: "1",
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(4);
      const report = JSON.parse(result.stdout);
      expect(report.receipt.completed[1].evidence.startup_gate).toBeUndefined();
      expect(report.summary).toMatchObject({ state: "prompt_delivery_uncertain", startupGate: "login" });
      // Claude ends that turn at sign-in and does not retry it, so the
      // backend's detail, not this advice, says what becomes of the brief.
      expect(report.summary.error.message.split("\n")[1])
        .toBe("The detail says what becomes of the task once they're past it.");
    } finally {
      await client.close();
    }
  });

  it("reports a pane failure without replaying the succeeded Run", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root, {
      error: {
        code: "client_space_changed",
        message: "Space changed before pane commit",
      },
    });
    try {
      const result = await runCliAsync(
        root,
        [
          "run",
          "--project",
          "dure",
          "--provider",
          "codex",
          "--idempotency-key",
          "run-presentation-failed-1",
          "--backend",
          "remote-a",
          "--json",
          prompt,
        ],
        {
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );

      // Exit 2 means nothing started; a started Run whose pane failed exits 3
      // so a caller that retries on 2 never starts a second agent.
      expect(result.status).toBe(3);
      expect(JSON.parse(result.stdout)).toMatchObject({
        summary: { state: "succeeded", presentation: "failed" },
        receipt: { state: "succeeded" },
        presentation: {
          state: "failed",
          error: {
            code: "client_space_changed",
            message: "Open its pane with dure runs open agent-0123456789abcdef0123456789abcdef " +
              "--space space-source --backend remote-a in the app.",
          },
        },
      });
      expect(
        JSON.parse(readFileSync(remote.log, "utf8")).map(
          ({ request }) => request.operation,
        ),
      ).toEqual(["agent_spawn.start", "agent_spawn.start"]);
      expect(client.requests).toHaveLength(1);
    } finally {
      await client.close();
    }
  });

  it("reports a worker its lead's column had no readable cell for as running without a pane", async () => {
    const run = async (json) => {
      const root = temporaryRoot();
      const remote = installRunRemoteFixture(root);
      const client = await installClientControlFixture(root, {
        capabilities: ["agent.run_background_v1"],
        capabilityFeatures: { "agent.run_background_v1": ["worker_column_floor_v1"] },
        result: {
          ok: true,
          reason: "worker_column_full",
          agent: {
            agentId: "agent-0123456789abcdef0123456789abcdef",
            sessionId: "session-0123456789abcdef0123456789abcdef",
          },
        },
      });
      try {
        const result = await runCliAsync(
          root,
          ["run", "--project", "dure", "--provider", "codex", "--idempotency-key",
            "run-column-full-1", "--backend", "remote-a", ...(json ? ["--json"] : []), prompt],
          {
            DURE_AGENT_SPAWN_LOG: remote.log,
            HMUX_SESSION_ID: "source-session",
            HMUX_WORKSPACE_ID: "source-workspace",
            PATH: `${remote.bin}:${process.env.PATH}`,
          },
        );
        return { ...result, requests: client.requests };
      } finally {
        await client.close();
      }
    };

    const json = await run(true);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout)).toMatchObject({
      summary: { state: "succeeded", presentation: "background", panelId: null },
      presentation: {
        state: "background",
        reason: "worker_column_full",
        agent: { agentId: "agent-0123456789abcdef0123456789abcdef" },
      },
    });
    expect(json.requests).toEqual([
      expect.objectContaining({
        url: "/hmux/attach",
        body: expect.objectContaining({ spaceId: "space-source", workerColumnFloor: true }),
      }),
    ]);

    const text = await run(false);
    expect(text.status, `${text.stdout}\n${text.stderr}`).toBe(0);
    expect(text.stdout).toContain(
      "pane\tbackground (worker_column_full); the Run continues without a pane. " +
        "dure runs open agent-0123456789abcdef0123456789abcdef --space ID gives it one.",
    );
  });

  it("rejects a client pane receipt for another runtime identity", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root, {
      result: {
        ok: true,
        pane: {
          spaceId: "space-other",
          desktopId: "space-other",
          panelId: "agent:agent-other",
          agentId: "agent-other",
          sessionId: "session-other",
          workspaceId: "workspace-other",
          runtime: "hmux_managed_v1",
          outcome: "created",
        },
      },
    });
    try {
      const result = await runCliAsync(
        root,
        [
          "run",
          "--project",
          "dure",
          "--provider",
          "codex",
          "--idempotency-key",
          "run-wrong-pane-receipt-1",
          "--backend",
          "remote-a",
          "--json",
          prompt,
        ],
        {
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );

      expect(result.status).toBe(3);
      expect(JSON.parse(result.stdout)).toMatchObject({
        receipt: { state: "succeeded" },
        presentation: {
          state: "failed",
          error: { code: "client_response_invalid" },
        },
      });
      expect(client.requests).toHaveLength(1);
    } finally {
      await client.close();
    }
  });

  it("keeps the Run's own exit status when its receipt did not succeed and the pane failed", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root, {
      error: {
        code: "client_space_mount_timeout",
        message: "Space did not mount",
      },
    });
    try {
      const result = await runCliAsync(
        root,
        [
          "run",
          "--project",
          "dure",
          "--provider",
          "codex",
          "--idempotency-key",
          "run-uncertain-pane-failed-1",
          "--backend",
          "remote-a",
          prompt,
        ],
        {
          DURE_AGENT_SPAWN_FIXTURE_APPLY_STATE: "prompt_delivery_uncertain",
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
          PATH: `${remote.bin}:${process.env.PATH}`,
        },
      );

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(1);
      expect(result.stdout).toContain(
        "pane\tfailed (client_space_mount_timeout); the Run continues headlessly.",
      );
      expect(client.requests).toHaveLength(1);
    } finally {
      await client.close();
    }
  });

  it("keeps bare spawn as a thin compatibility entry point to run", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(
      root,
      [
        "spawn",
        "--project",
        "dure",
        "--agent",
        "codex",
        "--prompt",
        prompt,
        "--no-worktree",
        "--idempotency-key",
        "spawn-compat-1",
        "--backend",
        "remote-a",
        "--json",
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.agent_spawn.apply",
      receipt: {
        state: "succeeded",
        plan: {
          request: {
            providerId: "codex",
            promptDigest,
            worktree: { kind: "project_root" },
          },
        },
      },
    });
    const observations = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(observations.map(({ request }) => request.operation)).toEqual([
      "agent_spawn.preview",
      "agent_spawn.apply",
    ]);
  });

  it("keeps promptless project-root spawn compatibility", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(
      root,
      [
        "spawn",
        "--project",
        "dure",
        "--agent",
        "codex",
        "--no-worktree",
        "--idempotency-key",
        "spawn-without-prompt-1",
        "--backend",
        "remote-a",
        "--json",
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      receipt: {
        state: "succeeded",
        plan: { request: { promptDigest: null } },
      },
      presentation: { state: "headless" },
    });
  });

  it("does not reinterpret --reuse on the canonical run command", () => {
    const root = temporaryRoot();
    const result = runCli(root, ["run", "--reuse", prompt]);

    expect(result.status).toBe(2);
    expect(result.stderr).toContain("Unknown flag --reuse.");
    expect(existsSync(join(root, "backend"))).toBe(false);
  });

  it.each([true, false])("can reuse a live agent after shutdown and keeps the reuse error schema (live %s)", async (live) => {
    const root = temporaryRoot();
    const agent = { id: "agent-old", name: "old", projectId: "project-1", provider: "codebuff",
      sessionId: "managed-old", runtime: "hmux_managed_v1" };
    const client = await installClientControlFixture(root, live ? { result: { ok: true, agent } }
      : { error: { code: "agent_reuse_not_found", message: "No live agent" } });
    try {
      const result = await runCliAsync(root, ["spawn", "--reuse", "--project", "dure", "--name", "old",
        "--provider", "codebuff", "--idempotency-key", "reuse-old", "--json", "review"]);
      expect(client.requests).toMatchObject([{ url: "/agent/reuse", body: { provider: "codebuff", prompt: "review" } }]);
      expect(result.status).toBe(live ? 0 : 2);
      const report = JSON.parse(live ? result.stdout : result.stderr.trim().split("\n").at(-1));
      expect(report.apiVersion).toBe("dure.agent-reuse/v1");
      if (live) expect(report).toMatchObject({ state: "reused", agent });
      else expect(report.error.code).toBe("agent_reuse_not_found");
      expect(existsSync(join(root, "backend"))).toBe(false);
    } finally {
      await client.close();
    }
  });

  it("preserves reuse as a client-only durable successor action", async () => {
    const root = temporaryRoot();
    const client = await installClientControlFixture(root, {
      result: {
        ok: true,
        agent: {
          id: "agent-cleaner",
          name: "cleaner",
          projectId: "project-1",
          provider: "codex",
          sessionId: "managed-successor",
          runtime: "hmux_managed_v1",
        },
      },
    });
    try {
      const result = await runCliAsync(root, [
        "spawn",
        "--reuse",
        "--project",
        "HebbianIDE",
        "--name",
        "cleaner",
        "--prompt",
        "continue",
        "--window-label",
        "main",
        "--idempotency-key",
        "reuse-cleaner-1",
        "--json",
      ]);

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({
        kind: "dure.agent.reuse",
        state: "reused",
        agent: {
          id: "agent-cleaner",
          sessionId: "managed-successor",
        },
      });
      expect(client.requests).toEqual([
        expect.objectContaining({
          method: "POST",
          url: "/agent/reuse",
          authorization: "Bearer client-control-token",
          body: {
            schemaVersion: 1,
            project: "HebbianIDE",
            name: "cleaner",
            prompt: "continue",
            idempotencyKey: "reuse-cleaner-1",
            windowLabel: "main",
          },
        }),
      ]);
      expect(existsSync(join(root, "backend-profiles.json"))).toBe(false);
      expect(existsSync(join(root, "backend"))).toBe(false);
    } finally {
      await client.close();
    }
  });

  it.each([
    ["project_not_found", "project 0123456789ab does not resolve to one Dure project", "project name from dure ls"],
    ["agent_reuse_not_found", "agent dure/cleaner is not safely reusable", "dure runs resume <agent-id>"],
  ])("explains a %s reuse refusal with the identity it needs and the recovery path", async (code, message, hint) => {
    const root = temporaryRoot();
    const client = await installClientControlFixture(root, { error: { code, message } });
    try {
      const result = await runCliAsync(root, ["spawn", "--reuse", "--project", "0123456789ab", "--name", "cleaner",
        "--idempotency-key", "reuse-cleaner-2", "--json"]);
      expect(result.status).toBe(2);
      const error = JSON.parse(result.stderr.trim().split("\n").at(-1)).error;
      expect(error.code).toBe(code);
      expect(error.message).toContain(message);
      expect(error.message).toContain(hint);
      expect(client.requests).toHaveLength(1);
    } finally {
      await client.close();
    }
  });

  it("routes the legacy implicit worktree through the canonical Run writer", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const result = runCli(
      root,
      [
        "spawn",
        "--project",
        "dure",
        "--agent",
        "codex",
        "--prompt",
        prompt,
        "--idempotency-key",
        "spawn-implicit-worktree-1",
        "--backend",
        "remote-a",
        "--json",
      ],
      {
        DURE_AGENT_SPAWN_LOG: remote.log,
        PATH: `${remote.bin}:${process.env.PATH}`,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(result.stdout).receipt.plan.request.worktree).toMatchObject({
      kind: "dedicated",
      branch: expect.stringMatching(/^agent\/codex-[a-f0-9]{12}$/),
    });
  });

  it("documents the daemonless preview/status split without creating state", () => {
    const root = temporaryRoot();
    const help = runCli(root, ["help"]);
    expect(help.status, help.stderr).toBe(0);
    expect(help.stdout).toContain(
      "dure spawn preview (--project <project> | --path <path>)",
    );
    expect(help.stdout).toContain("dure spawn apply --operation-id <id>");
    expect(help.stdout).toContain("dure spawn status (--operation-id <id>");
    expect(help.stdout).toContain(
      "dure run [--project <project> | --path <path>]",
    );
    expect(existsSync(join(root, "backend-profiles.json"))).toBe(false);
  });

  it("opens no Space pane by default when started by a known agent across zero, one, two panes and incomplete layouts (#2999)", async () => {
    const cases = [
      ["zero matching panes", clientPresentation([{ id: "space-a", name: "A", kind: "desktop", panes: [] }])],
      ["one matching pane", clientPresentation([{ id: "space-a", name: "A", kind: "desktop", panes: [managedPresentationPane()] }])],
      ["two matching panes", clientPresentation([
        { id: "space-a", name: "A", kind: "desktop", panes: [managedPresentationPane({ id: "agent:source-a" })] },
        { id: "space-b", name: "B", kind: "desktop", panes: [managedPresentationPane({ id: "agent:source-b" })] },
      ])],
      ["an incomplete layout", {
        ...clientPresentation([{ id: "space-a", name: "A", kind: "desktop", panes: [managedPresentationPane()] }]),
        complete: false,
        truncation: { spaces: true, panes: false, omittedSpaceCount: 1, omittedPaneCount: 0 },
      }],
    ];

    for (const [label, layout] of cases) {
      const root = temporaryRoot();
      const remote = installRunRemoteFixture(root);
      const client = await installClientControlFixture(root);
      writeFileSync(join(root, "agents.json"), JSON.stringify({
        version: 3,
        updatedAt: Date.now(),
        agents: [{ id: "agent-lead-1", name: "lead", provider: "claude", sessionId: "source-session" }],
        projects: [],
        clientPresentation: layout,
      }), { mode: 0o600 });
      try {
        const result = await runCliAsync(root, [
          "run", "--project", "dure", "--provider", "codex",
          "--idempotency-key", `run-agent-caller-${label.replaceAll(" ", "-")}`,
          "--backend", "remote-a", "--json", prompt,
        ], {
          DURE_AGENT_SPAWN_LOG: remote.log,
          HMUX_SESSION_ID: "source-session",
          HMUX_WORKSPACE_ID: "source-workspace",
          PATH: `${remote.bin}:${process.env.PATH}`,
        });
        expect(result.status, `${label}: ${result.stdout}\n${result.stderr}`).toBe(0);
        expect(JSON.parse(result.stdout)).toMatchObject({
          summary: { state: "succeeded", presentation: "headless", panelId: null, spaceId: null },
          presentation: { state: "headless", reason: "agent_caller" },
        });
        expect(client.requests, label).toEqual([]);
      } finally {
        await client.close();
      }
    }

    // Explicit --space still validates before launch and refuses an unknown Space.
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root);
    writeFileSync(join(root, "agents.json"), JSON.stringify({
      version: 3,
      updatedAt: Date.now(),
      agents: [{ id: "agent-lead-1", name: "lead", provider: "claude", sessionId: "source-session" }],
      projects: [],
      clientPresentation: clientPresentation([{ id: "space-a", name: "A", kind: "desktop", panes: [managedPresentationPane()] }]),
    }), { mode: 0o600 });
    try {
      const unknown = await runCliAsync(root, [
        "run", "--project", "dure", "--provider", "codex",
        "--space", "NoSuchSpace", "--backend", "remote-a", "--json", prompt,
      ], {
        DURE_AGENT_SPAWN_LOG: remote.log,
        HMUX_SESSION_ID: "source-session",
        HMUX_WORKSPACE_ID: "source-workspace",
        PATH: `${remote.bin}:${process.env.PATH}`,
      });
      expect(unknown.status).toBe(2);
      expect(JSON.parse(unknown.stderr)).toMatchObject({ error: { code: "client_space_not_found" } });
      expect(existsSync(remote.log)).toBe(false);
    } finally {
      await client.close();
    }
  });

  it("opens no Space pane when started from a Chat agent shell (DURE_AGENT_ID) (#2999)", async () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const client = await installClientControlFixture(root);
    try {
      const result = await runCliAsync(root, [
        "run", "--project", "dure", "--provider", "codex",
        "--idempotency-key", "run-chat-caller-1", "--backend", "remote-a", "--json", prompt,
      ], {
        DURE_AGENT_SPAWN_LOG: remote.log,
        DURE_AGENT_ID: "agent-chat-lead-1",
        HMUX_SESSION_ID: "source-session",
        HMUX_WORKSPACE_ID: "source-workspace",
        PATH: `${remote.bin}:${process.env.PATH}`,
      });
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({
        summary: { state: "succeeded", presentation: "headless", panelId: null },
        presentation: { state: "headless", reason: "agent_caller" },
      });
      expect(client.requests).toEqual([]);
    } finally {
      await client.close();
    }
  });

  it("reads dure run and spawn briefs from --prompt-file or stdin (-) without exposing them on argv (#2179)", () => {
    const root = temporaryRoot();
    const remote = installRunRemoteFixture(root);
    const briefPath = join(root, "brief.md");
    const briefText = "Brief from file with secret-marker-2179\nand a second line.";
    writeFileSync(briefPath, briefText, { mode: 0o600 });
    const env = {
      ...process.env,
      DURE_APP_CHANNEL: "stable",
      DURE_HOME: root,
      DURE_AGENT_SPAWN_LOG: remote.log,
      PATH: `${remote.bin}:${process.env.PATH}`,
    };

    const fromFile = spawnSync(process.execPath, [
      cliPath, "run", "--project", "dure", "--provider", "codex",
      "--backend", "remote-a", "--json", "--prompt-file", briefPath,
    ], { encoding: "utf8", env });
    expect(fromFile.status, `${fromFile.stdout}\n${fromFile.stderr}`).toBe(0);
    let requests = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(requests.find(({ request }) => request.operation === "agent_spawn.start" && !request.body.prepareOnly).request.body.note).toBe(briefText);
    rmSync(remote.log);

    for (const stdinArgs of [["--prompt-file", "-"], ["-"]]) {
      const fromStdin = spawnSync(process.execPath, [
        cliPath, "run", "--project", "dure", "--provider", "codex",
        "--backend", "remote-a", "--json", ...stdinArgs,
      ], { encoding: "utf8", env, input: "Brief from stdin 2179" });
      expect(fromStdin.status, `${stdinArgs}: ${fromStdin.stdout}\n${fromStdin.stderr}`).toBe(0);
      requests = JSON.parse(readFileSync(remote.log, "utf8"));
      expect(requests.find(({ request }) => request.operation === "agent_spawn.start" && !request.body.prepareOnly).request.body.note).toBe("Brief from stdin 2179");
      rmSync(remote.log);
    }

    // --lead prepends the lead brief to the file content.
    const leadFromFile = spawnSync(process.execPath, [
      cliPath, "run", "--project", "dure", "--provider", "codex",
      "--lead", "--backend", "remote-a", "--json", "--prompt-file", briefPath,
    ], { encoding: "utf8", env });
    expect(leadFromFile.status, `${leadFromFile.stdout}\n${leadFromFile.stderr}`).toBe(0);
    requests = JSON.parse(readFileSync(remote.log, "utf8"));
    const leadNote = requests.find(({ request }) => request.operation === "agent_spawn.start" && !request.body.prepareOnly).request.body.note;
    expect(leadNote).toContain("dure-lead");
    expect(leadNote).toContain(briefText);
    rmSync(remote.log);

    // dure spawn also accepts --prompt-file.
    const spawnFile = spawnSync(process.execPath, [
      cliPath, "spawn", "--project", "dure", "--provider", "codex",
      "--backend", "remote-a", "--json", "--prompt-file", briefPath,
    ], { encoding: "utf8", env });
    expect(spawnFile.status, `${spawnFile.stdout}\n${spawnFile.stderr}`).toBe(0);
    requests = JSON.parse(readFileSync(remote.log, "utf8"));
    expect(requests.find(({ request }) => request.operation === "agent_spawn.apply").request.body.prompt).toBe(briefText);
    rmSync(remote.log);

    // Conflicting --prompt-file + positional prompt is refused before launch.
    const conflict = spawnSync(process.execPath, [
      cliPath, "run", "--project", "dure", "--provider", "codex",
      "--backend", "remote-a", "--prompt-file", briefPath, "extra words",
    ], { encoding: "utf8", env });
    expect(conflict.status).toBe(2);
    expect(conflict.stderr).toContain("--prompt-file");
    expect(existsSync(remote.log)).toBe(false);

    // Missing file is refused cleanly before launch.
    const missing = spawnSync(process.execPath, [
      cliPath, "run", "--project", "dure", "--provider", "codex",
      "--backend", "remote-a", "--json", "--prompt-file", join(root, "missing.md"),
    ], { encoding: "utf8", env });
    expect(missing.status).toBe(2);
    expect(JSON.parse(missing.stderr)).toMatchObject({ error: { code: "run_prompt_input_failed" } });
    expect(existsSync(remote.log)).toBe(false);
  });
});

describe("Run preview deadlines", () => {
  afterEach(() => vi.useRealTimers());

  // Exercise the transport's profile cap as well as the command's deadline.
  async function run(answers, { newAgent = true, listProjects = false, offers = [], ...options } = {}) {
    vi.useFakeTimers();
    const capabilities = newAgent ? ["agent_spawn.start.v1"] : ["agent_spawn.preview.v2", "agent_spawn.apply"];
    if (listProjects) capabilities.push("projects.list");
    capabilities.push(...offers);
    const { profile } = managedLocalCatalog(temporaryRoot(), capabilities);
    profile.deadlineMs = 10_000;
    const calls = [];
    const warnings = [];
    const started = Date.now();
    const planned = canonicalNativeReceipt(request(newAgent ? { agentNameSupplied: true } : {}));
    const launched = succeededNativeReceipt();
    launched.plan = planned.plan;
    const localExchange = async (_endpoint, input, { deadlineMs }) => {
      const { operation, body, requestId } = JSON.parse(input);
      const answer = answers[calls.length];
      calls.push({ operation, body, deadlineMs, required: JSON.parse(input).expected.requiredCapabilities });
      if (answer === "timeout" || answer >= deadlineMs) {
        vi.advanceTimersByTime(deadlineMs);
        return { kind: "timeout" };
      }
      if (typeof answer === "string") return { kind: answer };
      vi.advanceTimersByTime(answer ?? 0);
      const preview = operation === "agent_spawn.preview" || body.prepareOnly;
      return { kind: "success", stdout: JSON.stringify({
        schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response", requestId,
        backend: { id: profile.expected.backendId, generation: profile.expected.generation,
          protocol: profile.expected.protocol.minimum, capabilities, observedAtMs: Date.now() },
        result: operation === "projects.list" ? { schemaVersion: 1, complete: true, projects: [
          { id: "dure", displayName: "Tools", rootId: `root_${"a".repeat(32)}`, repositoryId: `repo_${"b".repeat(32)}` },
        ] } : { schemaVersion: 1, receipt: preview ? planned : launched,
          ...(newAgent ? { place: { kind: "project", projectId: "dure", path: "/repo/dure" },
            conversation: preview ? null : { conversation: "personal-start", seq: 1 } } : {}) },
      }) };
    };
    const { report } = await collectAgentRun({
      ...request(), prompt, newAgent, agentNameSupplied: true, ...options,
      warn: (line) => warnings.push({ line, at: Date.now() - started }),
      backend: { profile, transportOptions: { localExchange } },
    });
    expect(vi.getTimerCount()).toBe(0);
    expect(profile.deadlineMs).toBe(10_000);
    return { calls, report, warnings };
  }

  it.each(["cline", "oh-my-pi"])("requires the backend approval capability only for an explicit %s choice", async (providerId) => {
    const permissionOverride = "require_approvals";
    const refused = await run([], { providerId, permissionOverride });
    expect(refused.calls).toHaveLength(0);
    expect(refused.report.error.message).toContain("is older and starts");
    expect(refused.report.error.message).toContain("leave out --permission-override");
    expect((await run([], { providerId })).calls.length).toBeGreaterThan(0);
    const current = await run([], { providerId, permissionOverride, offers: ["agent_spawn.command_approval.v1"] });
    expect(current.calls[0].body.permissionOverride).toBe(permissionOverride);
    expect(current.calls[0].required).toContain("agent_spawn.command_approval.v1");
  });

  it("tells a backend that takes it that nobody attends a script's start", async () => {
    const told = async (unattended, offers) => (await run([], { unattended, offers })).calls.map(({ body }) => body.unattended);
    expect(await told(true, ["agent_spawn.unattended.v1"])).toEqual([true, true]);
    expect(await told(true, [])).toEqual([undefined, undefined]);
    expect(await told(false, ["agent_spawn.unattended.v1"])).toEqual([undefined, undefined]);
  });

  it("does not assign the ambient agent to a person's start through the shared runner", async () => {
    vi.stubEnv("DURE_AGENT_ID", "agent-in-the-environment");
    try {
      const { calls } = await run([], { offers: ["agent_spawn.started_by_agent.v1"], appSelected: true });
      expect(calls).toHaveLength(2);
      for (const { body } of calls) expect(body).not.toHaveProperty("startedByAgent");
    } finally {
      vi.unstubAllEnvs();
    }
  });

  const waiting = [{ line: "Waiting for the backend to preview the Run...\n", at: 3_000 }];

  it("waits 15 seconds for preparation and says so once after three seconds", async () => {
    const { calls, report, warnings } = await run([8_000]);
    expect(calls.map(({ deadlineMs }) => deadlineMs)).toEqual([15_000, 10_000]);
    expect(report.receipt.state).toBe("succeeded");
    expect(warnings).toEqual(waiting);
    expect(formatAgentRun(report)).not.toContain("Waiting");
  });

  it("stays quiet for a quick preview even during a slow start", async () => {
    const { report, warnings } = await run([2_999, 5_000]);
    expect(report.receipt.state).toBe("succeeded");
    expect(warnings).toEqual([]);
  });

  it("retries only preparation with the same key and starts exactly once", async () => {
    const { calls, report, warnings } = await run(["timeout", 4_000]);
    expect(calls.map(({ operation, body }) => [operation, body.prepareOnly, body.idempotencyKey])).toEqual([
      ["agent_spawn.start", true, "spawn-request-1"],
      ["agent_spawn.start", true, "spawn-request-1"],
      ["agent_spawn.start", false, "spawn-request-1"],
    ]);
    expect(calls[1]).toEqual(calls[0]);
    expect(report.receipt.state).toBe("succeeded");
    expect(warnings).toEqual(waiting);
  });

  it("retries a legacy preview with the same key and applies the plan once", async () => {
    const { calls, report, warnings } = await run(["timeout", 4_000], { newAgent: false });
    expect(calls.map(({ operation }) => operation)).toEqual(["agent_spawn.preview", "agent_spawn.preview", "agent_spawn.apply"]);
    expect(calls[0]).toMatchObject({ deadlineMs: 15_000, body: { idempotencyKey: "spawn-request-1" } });
    expect(calls[1]).toEqual(calls[0]);
    expect(calls[2].body.operationId).toBe(report.receipt.operationId);
    expect(report.receipt.state).toBe("succeeded");
    expect(warnings).toEqual(waiting);
  });

  it.each([false, true])("reports two preview timeouts with a generated key once and never launches (json %s)", async (json) => {
    const { calls, report, warnings } = await run(["timeout", "timeout"], { json, generatedKey: true });
    expect(calls.map(({ body }) => body.prepareOnly)).toEqual([true, true]);
    expect(warnings).toEqual(json ? [] : waiting);
    expect(agentSpawnQueryExitCode(report)).toBe(2);
    expect(formatAgentRun(report)).toBe("The backend did not answer in time. Nothing was started.");
    expect(report).toMatchObject({
      kind: "dure.agent_spawn.error", action: "preview", complete: false, durationMs: 30_000,
      limits: { deadlineMs: 15_000, maxOutputBytes: 262_144 },
      error: { code: "backend_transport_timeout", profileId: "local", message: "the backend request exceeded its deadline" },
    });
  });

  const suppliedKeyTimeout = "The backend did not answer in time. This command started nothing. Retry with the same --idempotency-key.";

  it("limits the assurance to this command when an earlier launch may have used the key", async () => {
    const { report } = await run(["timeout", "timeout"]);
    expect(formatAgentRun(report)).toBe(suppliedKeyTimeout);
    expect(JSON.parse(JSON.stringify(report)).error).toEqual({
      code: "backend_transport_timeout", profileId: "local", message: "the backend request exceeded its deadline",
    });
    report.error.message = "A reworded transport timeout";
    expect(formatAgentRun(report)).toBe(suppliedKeyTimeout);
  });

  it.each([false, true])("announces a standalone spawn preview once across its retry (json %s)", async (json) => {
    vi.useFakeTimers();
    const stderr = vi.spyOn(process.stderr, "write").mockReturnValue(true);
    try {
      const requestBackend = vi.fn(async () => {
        vi.advanceTimersByTime(15_000);
        throw new BackendTransportError("backend_transport_timeout");
      });
      const report = await collectAgentSpawnQuery({ ...request(), prompt, action: "preview", previewWait: createPreviewWait({ json }),
        backend: { profile: profile() }, requestBackend });
      expect(requestBackend).toHaveBeenCalledTimes(2);
      expect(stderr.mock.calls).toEqual(json ? [] : [[waiting[0].line]]);
      expect(formatAgentSpawnQuery(report)).toBe(suppliedKeyTimeout);
      expect(vi.getTimerCount()).toBe(0);
    } finally { stderr.mockRestore(); }
  });

  it.each([true, false])("shares the preview wait with project selection (newAgent %s)", async (newAgent) => {
    const { calls, warnings, report } = await run([2_000, 14_000], { newAgent, listProjects: true, projectId: "Tools" });
    expect(calls[0]).toMatchObject({ operation: "projects.list", deadlineMs: 15_000 });
    const place = { kind: "project", projectId: "dure" };
    expect(calls[1]).toMatchObject({ body: newAgent ? { place, prepareOnly: true } : { projectId: "dure" }, deadlineMs: 15_000 });
    expect(warnings).toEqual(waiting);
    expect(report.receipt.state).toBe("succeeded");
  });

  it.each([undefined, 30, 60_000])("stops on project lookup timeout with deadline %s", async (deadlineMs) => {
    const { calls, warnings, report } = await run(["timeout"], { deadlineMs, listProjects: true, projectId: "Tools" });
    expect(calls.map((call) => [call.operation, call.deadlineMs])).toEqual([["projects.list", deadlineMs ?? 15_000]]);
    expect(warnings).toEqual(deadlineMs === 30 ? [] : waiting);
    expect(report.error.code).toBe("backend_transport_timeout");
    expect(agentSpawnQueryExitCode(report)).toBe(2);
    expect(formatAgentRun(report)).toBe(suppliedKeyTimeout);
  });

  it("keeps the typed ID after a non-timeout failure to list projects", async () => {
    const { calls, report } = await run(["unavailable"], { listProjects: true });
    expect(calls.map(({ operation }) => operation)).toEqual(["projects.list", "agent_spawn.start", "agent_spawn.start"]);
    expect(report.receipt.state).toBe("succeeded");
  });

  it("keeps the launch profile cap even with a longer explicit preview deadline", async () => {
    const { calls, report } = await run([11_000, 12_000, 0], { listProjects: true, projectId: "Tools", deadlineMs: 60_000 });
    expect(calls.map(({ deadlineMs }) => deadlineMs)).toEqual([60_000, 60_000, 10_000]);
    expect(report.receipt.state).toBe("succeeded");
  });

  it.each([1, 15_000, 60_000])("honours an explicit %i ms without retrying", async (deadlineMs) => {
    const { calls, report } = await run(["timeout"], { deadlineMs });
    expect(calls.map((call) => call.deadlineMs)).toEqual([deadlineMs]);
    expect(report.error.code).toBe("backend_transport_timeout");
  });

  it.each([0, 60_001])("refuses a preview deadline of %i before transport", async (deadlineMs) => {
    const { calls, report } = await run([], { deadlineMs });
    expect(calls).toEqual([]);
    expect(report.error.code).toBe("agent_spawn_request_invalid");
  });

  it.each([true, false])("never retries a timed-out launch (newAgent %s)", async (newAgent) => {
    const { calls, report, warnings } = await run([0, "timeout"], { newAgent });
    expect(calls).toHaveLength(2);
    expect(calls[1]).toMatchObject(newAgent ? { operation: "agent_spawn.start", body: { prepareOnly: false } }
      : { operation: "agent_spawn.apply" });
    expect(warnings).toEqual([]);
    expect(report).toMatchObject({ action: "apply", error: { code: "backend_transport_timeout" } });
    expect(formatAgentRun(report)).not.toContain("Nothing was started");
  });

  it("keeps the status deadline and does not retry a status read", async () => {
    const requestBackend = vi.fn().mockRejectedValue(new BackendTransportError("backend_transport_timeout"));
    const report = await collectAgentSpawnQuery({ action: "status", operationId: "spawn-1",
      backend: { profile: profile() }, requestBackend });
    expect(requestBackend).toHaveBeenCalledOnce();
    expect(requestBackend.mock.calls[0][2].deadlineMs).toBe(2_500);
    expect(report.error.code).toBe("backend_transport_timeout");
  });

  it("sends only the status selector when given the original Run options", async () => {
    const requestBackend = vi.fn().mockResolvedValue(backendResult({ schemaVersion: 1, receipt: null }));
    await collectAgentSpawnQuery({ ...request(), newAgent: true, prompt, action: "status",
      backend: { profile: profile() }, requestBackend });
    expect(requestBackend.mock.calls[0][1]).toEqual({
      operation: "agent_spawn.status", requiredCapabilities: ["agent_spawn.status"],
      body: { schemaVersion: 1, idempotencyKey: "spawn-request-1" },
    });
  });

  it("still refuses New on a backend without start support", async () => {
    const requestBackend = vi.fn();
    const { report } = await collectAgentRun({ ...request(), prompt, newAgent: true, deadlineMs: 500,
      backend: { profile: profile() }, requestBackend });
    expect(requestBackend).not.toHaveBeenCalled();
    expect(report.error.code).toBe("agent_spawn_start_unsupported");
    expect(report.limits.deadlineMs).toBe(500);
  });

  it("returns a different transport failure immediately", async () => {
    const { calls, report, warnings } = await run(["unavailable"]);
    expect(calls).toHaveLength(1);
    expect(warnings).toEqual([]);
    expect(report.error.code).toBe("backend_transport_unavailable");
  });
});

describe("agent spawn apply deadline", () => {
  it("an apply with the CLI's own default deadline is a valid request that reaches the backend", async () => {
    // Regression: e4174111b raised the apply default to 185s above the single
    // 60s cap, so every `dure run` refused its own apply as request_invalid.
    expect(DEFAULT_AGENT_SPAWN_APPLY_DEADLINE_MS).toBeLessThanOrEqual(
      MAX_AGENT_SPAWN_APPLY_DEADLINE_MS,
    );
    const seen = [];
    const value = succeededStructuredReceipt();
    const report = await collectAgentSpawnQuery({
      action: "apply",
      operationId: value.operationId,
      planToken: value.plan.planToken,
      expectedLastSequence: 1,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async (_profile, backendRequest) => {
        seen.push(backendRequest);
        return backendResult({ schemaVersion: 1, receipt: value });
      },
    });
    expect(report).toMatchObject({ kind: "dure.agent_spawn.apply", complete: true });
    expect(seen).toHaveLength(1);
    expect(report.limits.deadlineMs).toBe(DEFAULT_AGENT_SPAWN_APPLY_DEADLINE_MS);
  });

  it("still refuses a deadline above the action's cap before transport", async () => {
    const report = await collectAgentSpawnQuery({
      action: "apply",
      operationId: "spawn-1",
      planToken: `sha256:${"a".repeat(64)}`,
      expectedLastSequence: 1,
      deadlineMs: MAX_AGENT_SPAWN_APPLY_DEADLINE_MS + 1,
      backend: { profile: profile(), transportOptions: {} },
      requestBackend: async () => {
        throw new Error("must not reach the backend");
      },
    });
    expect(report).toMatchObject({ error: { code: "agent_spawn_request_invalid" } });
  });
});
