import { createHash } from "node:crypto";
import { describe, expect, it, vi } from "vitest";
import { collectAgentRun, formatAgentRun } from "../cli/lib/agent-run.mjs";
import { collectAgentSpawnQuery } from "../cli/lib/agent-spawn-query.mjs";
import {
  EMPTY_PROVIDER_LAUNCH_DEFAULTS_FINGERPRINT,
  needsDefaultsDocumentForReceiptPermission,
  resolvePlannedPermission,
  resolveReceiptPermission,
} from "../cli/lib/contracts/permission-resolution.mjs";
import { runReceiptSummary } from "../cli/lib/run-presentation.mjs";
import { formatAgentSpawnQuery } from "../cli/lib/spawn-receipt-text.mjs";
import {
  request,
  succeededNativeReceipt,
  succeededStructuredReceipt,
} from "./fixtures/agent-spawn-receipts.mjs";

const FINGERPRINT_NON_EMPTY = `sha256:${"a".repeat(64)}`;
const FINGERPRINT_OTHER = `sha256:${"d".repeat(64)}`;

function remoteProfile(capabilities = [
  "agent_spawn.preview.v2",
  "agent_spawn.apply",
  "agent_spawn.status",
  "provider_launch_defaults.get",
]) {
  return {
    id: "build-box",
    transport: { kind: "ssh", host: "build.example.test", port: 22, user: "dev" },
    expected: { capabilities },
    deadlineMs: 2_500,
  };
}

function backendAnswer(result, capabilities) {
  return {
    backend: {
      id: "remote-a-backend",
      generation: "remote-a-generation-1",
      protocol: { major: 1, minor: 0 },
      capabilities,
      observedAtMs: Date.now(),
    },
    result,
  };
}

describe("shared permission resolution contract", () => {
  it("matches the Rust empty provider launch defaults fingerprint", () => {
    const expected = `sha256:${createHash("sha256").update(Buffer.from("dure.provider_launch_defaults/v1\0")).digest("hex")}`;
    expect(EMPTY_PROVIDER_LAUNCH_DEFAULTS_FINGERPRINT).toBe(expected);
  });

  it("resolves planned permissions across override, saved backend default, and backend fallback", () => {
    const empty = { defaults: {} };
    const saved = {
      defaults: {
        claude: { permissionMode: "bypass_approvals" },
        codex: { permissionMode: "require_approvals" },
      },
    };
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: "auto_edit", defaultsDocument: null }))
      .toEqual({ mode: "auto_edit", origin: "override" });
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: "require_approvals", defaultsDocument: saved }))
      .toEqual({ mode: "default", origin: "override" });
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: "bypass_approvals", defaultsDocument: empty }))
      .toEqual({ mode: "skip_permissions", origin: "override" });
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: "inherit", defaultsDocument: saved }))
      .toEqual({ mode: "skip_permissions", origin: "backend_default" });
    expect(resolvePlannedPermission({ providerId: "codex", permissionOverride: "inherit", defaultsDocument: saved }))
      .toEqual({ mode: "default", origin: "backend_default" });
    expect(resolvePlannedPermission({ providerId: "gemini", permissionOverride: "inherit", defaultsDocument: saved }))
      .toEqual({ mode: "default", origin: "backend_fallback" });
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: null, defaultsDocument: empty }))
      .toEqual({ mode: "default", origin: "backend_fallback" });
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: "inherit", defaultsDocument: null }))
      .toBeNull();
    // Unrecognized override values, empty provider IDs, or non-map defaults must not fall through to defaults.
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: "plan", defaultsDocument: saved }))
      .toBeNull();
    expect(resolvePlannedPermission({ providerId: "", permissionOverride: "inherit", defaultsDocument: saved }))
      .toBeNull();
    expect(resolvePlannedPermission({ providerId: "claude", permissionOverride: "inherit", defaultsDocument: { defaults: [] } }))
      .toBeNull();
  });

  it("resolves receipt permissions without guessing when a non-empty defaults revision is unverified", () => {
    const legacy = succeededNativeReceipt();
    delete legacy.plan.providerLaunchDefaults;
    expect(needsDefaultsDocumentForReceiptPermission(legacy.plan)).toBe(false);
    expect(resolveReceiptPermission(legacy.plan)).toEqual({
      mode: "default",
      origin: null,
    });

    const legacyPlanMode = succeededNativeReceipt();
    legacyPlanMode.plan.request.permissionMode = "plan";
    expect(resolveReceiptPermission(legacyPlanMode.plan)).toBeNull();

    const mismatchedOverride = succeededStructuredReceipt(request({ permissionOverride: "bypass_approvals" }));
    mismatchedOverride.plan.request.permissionMode = "default";
    expect(resolveReceiptPermission(mismatchedOverride.plan)).toEqual({
      mode: "default",
      origin: null,
    });

    const autoEditWithoutOverride = succeededStructuredReceipt();
    autoEditWithoutOverride.plan.request.permissionMode = "auto_edit";
    expect(resolveReceiptPermission(autoEditWithoutOverride.plan)).toEqual({
      mode: "auto_edit",
      origin: null,
    });
    const fallbackZero = succeededNativeReceipt();
    expect(needsDefaultsDocumentForReceiptPermission(fallbackZero.plan)).toBe(false);
    expect(resolveReceiptPermission(fallbackZero.plan)).toEqual({
      mode: "default",
      origin: "backend_fallback",
    });

    const clearedEmpty = succeededNativeReceipt();
    clearedEmpty.plan.providerLaunchDefaults.revision = 4;
    clearedEmpty.plan.providerLaunchDefaults.fingerprint = EMPTY_PROVIDER_LAUNCH_DEFAULTS_FINGERPRINT;
    expect(needsDefaultsDocumentForReceiptPermission(clearedEmpty.plan)).toBe(false);
    expect(resolveReceiptPermission(clearedEmpty.plan)).toEqual({
      mode: "default",
      origin: "backend_fallback",
    });

    const savedBypass = succeededStructuredReceipt();
    savedBypass.plan.request.permissionMode = "skip_permissions";
    savedBypass.plan.providerLaunchDefaults.revision = 2;
    savedBypass.plan.providerLaunchDefaults.fingerprint = FINGERPRINT_NON_EMPTY;
    expect(needsDefaultsDocumentForReceiptPermission(savedBypass.plan)).toBe(false);
    expect(resolveReceiptPermission(savedBypass.plan)).toEqual({
      mode: "skip_permissions",
      origin: "backend_default",
    });

    const explicitOverride = succeededStructuredReceipt(request({ permissionOverride: "auto_edit" }));
    expect(needsDefaultsDocumentForReceiptPermission(explicitOverride.plan)).toBe(false);
    expect(resolveReceiptPermission(explicitOverride.plan)).toEqual({
      mode: "auto_edit",
      origin: "override",
    });

    const ambiguous = succeededNativeReceipt();
    ambiguous.plan.providerLaunchDefaults.revision = 2;
    ambiguous.plan.providerLaunchDefaults.fingerprint = FINGERPRINT_NON_EMPTY;
    expect(needsDefaultsDocumentForReceiptPermission(ambiguous.plan)).toBe(true);
    expect(resolveReceiptPermission(ambiguous.plan)).toEqual({
      mode: "default",
      origin: null,
    });
    expect(
      resolveReceiptPermission(ambiguous.plan, {
        fingerprint: FINGERPRINT_NON_EMPTY,
        defaults: { codex: { permissionMode: "require_approvals" } },
      }),
    ).toEqual({ mode: "default", origin: "backend_default" });
    expect(
      resolveReceiptPermission(ambiguous.plan, {
        fingerprint: FINGERPRINT_NON_EMPTY,
        defaults: { claude: { permissionMode: "bypass_approvals" } },
      }),
    ).toEqual({ mode: "default", origin: "backend_fallback" });
    expect(
      resolveReceiptPermission(ambiguous.plan, {
        fingerprint: FINGERPRINT_OTHER,
        defaults: { codex: { permissionMode: "require_approvals" } },
      }),
    ).toEqual({ mode: "default", origin: null });

    const cloud = succeededStructuredReceipt(request({ worktree: { kind: "cloud" } }));
    expect(needsDefaultsDocumentForReceiptPermission(cloud.plan)).toBe(false);
    expect(resolveReceiptPermission(cloud.plan)).toBeNull();
  });
});

describe("CLI spawn and run receipts expose effective approval mode and origin", () => {
  it("reports backend_fallback with zero extra RPCs when the remote backend has no saved defaults", async () => {
    const value = succeededNativeReceipt();
    const calls = [];
    const profile = remoteProfile();
    const report = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile },
      requestBackend: async (_profile, req) => {
        calls.push(req.operation);
        return backendAnswer({ schemaVersion: 1, receipt: value }, profile.expected.capabilities);
      },
    });
    expect(calls).toEqual(["agent_spawn.status"]);
    expect(report.permission).toEqual({ mode: "default", origin: "backend_fallback" });
    expect(runReceiptSummary(report)).toMatchObject({
      permissionMode: "default",
      permissionOrigin: "backend_fallback",
    });
    expect(formatAgentRun(report)).toContain("\npermission\tdefault (backend_fallback)\n");
  });

  it("verifies non-empty remote defaults against the plan fingerprint to distinguish backend_fallback from backend_default", async () => {
    const makeAmbiguous = (providerId) => {
      const value = succeededNativeReceipt();
      value.plan.request.providerId = providerId;
      value.completed[1].inputs.provider_id = providerId;
      value.completed[1].evidence.session.providerId = providerId;
      value.plan.providerLaunchDefaults.revision = 3;
      value.plan.providerLaunchDefaults.fingerprint = FINGERPRINT_NON_EMPTY;
      return value;
    };
    const profile = remoteProfile([
      "agent_spawn.status",
      "provider_launch_defaults.get",
      "provider_launch_defaults.features.v1",
    ]);
    const document = {
      schemaVersion: 2,
      revision: 3,
      defaults: {
        claude: { permissionMode: "require_approvals", features: ["experimental_code_mode"] },
      },
      fingerprint: FINGERPRINT_NON_EMPTY,
    };
    const runStatus = async (providerId) => {
      const value = makeAmbiguous(providerId);
      const calls = [];
      const report = await collectAgentSpawnQuery({
        action: "status",
        operationId: value.operationId,
        backend: { profile },
        requestBackend: async (_profile, req) => {
          calls.push(req);
          if (req.operation === "agent_spawn.status") {
            return backendAnswer({ schemaVersion: 1, receipt: value }, profile.expected.capabilities);
          }
          if (req.operation === "provider_launch_defaults.get") {
            return backendAnswer({ schemaVersion: 1, document }, profile.expected.capabilities);
          }
          throw new Error(`Unexpected operation ${req.operation}`);
        },
      });
      return { report, calls };
    };

    const codex = await runStatus("codex");
    expect(codex.calls.map((c) => c.operation)).toEqual(["agent_spawn.status", "provider_launch_defaults.get"]);
    expect(codex.calls[1].body).toEqual({ schemaVersion: 2 });
    expect(codex.report.permission).toEqual({ mode: "default", origin: "backend_fallback" });
    expect(formatAgentSpawnQuery(codex.report)).toContain("\npermission\tdefault (backend_fallback)\n");

    const claude = await runStatus("claude");
    expect(claude.report.permission).toEqual({ mode: "default", origin: "backend_default" });
    expect(formatAgentSpawnQuery(claude.report)).toContain("\npermission\tdefault (backend_default)\n");
  });

  it("keeps the Run receipt intact and omits an unproven origin when defaults changed or cannot be read", async () => {
    const value = succeededNativeReceipt();
    value.plan.providerLaunchDefaults.revision = 2;
    value.plan.providerLaunchDefaults.fingerprint = FINGERPRINT_NON_EMPTY;
    const profile = remoteProfile();
    const report = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile },
      requestBackend: async (_profile, req) => {
        if (req.operation === "agent_spawn.status") {
          return backendAnswer({ schemaVersion: 1, receipt: value }, profile.expected.capabilities);
        }
        throw new Error("defaults unavailable");
      },
    });
    expect(report.complete).toBe(true);
    expect(report.permission).toEqual({ mode: "default", origin: null });
    expect(runReceiptSummary(report)).toMatchObject({
      permissionMode: "default",
      permissionOrigin: null,
    });
    const text = formatAgentRun(report);
    expect(text).toContain("\npermission\tdefault\n");
    expect(text).not.toContain("permission\tdefault (");
  });

  it("reads provider_launch_defaults at most once during dure run and preserves explicit overrides", async () => {
    const planned = succeededNativeReceipt();
    planned.plan.providerLaunchDefaults.revision = 1;
    planned.plan.providerLaunchDefaults.fingerprint = FINGERPRINT_NON_EMPTY;
    const previewReceipt = {
      ...planned,
      state: "applying",
      lastSequence: 1,
      completed: [],
      recovery: { kind: "continue", stage: "worktree", next_attempt: 1 },
    };
    const profile = remoteProfile([
      "agent_spawn.preview.v2",
      "agent_spawn.apply",
      "provider_launch_defaults.get",
    ]);
    const calls = [];
    const { report } = await collectAgentRun({
      projectId: "dure",
      providerId: "codex",
      agentName: "codex-1",
      prompt: "never serialize this prompt",
      idempotencyKey: "spawn-request-1",
      worktree: planned.plan.request.worktree,
      backend: { profile },
      requestBackend: async (_profile, req) => {
        calls.push(req.operation);
        if (req.operation === "agent_spawn.preview") {
          return backendAnswer({ schemaVersion: 1, receipt: previewReceipt }, profile.expected.capabilities);
        }
        if (req.operation === "agent_spawn.apply") {
          return backendAnswer({ schemaVersion: 1, receipt: planned }, profile.expected.capabilities);
        }
        if (req.operation === "provider_launch_defaults.get") {
          return backendAnswer(
            {
              schemaVersion: 1,
              document: {
                schemaVersion: 1,
                revision: 1,
                defaults: { claude: { permissionMode: "bypass_approvals" } },
                fingerprint: FINGERPRINT_NON_EMPTY,
              },
            },
            profile.expected.capabilities,
          );
        }
        throw new Error(`Unexpected operation ${req.operation}`);
      },
      warn: vi.fn(),
    });
    expect(calls).toEqual(["agent_spawn.preview", "agent_spawn.apply", "provider_launch_defaults.get"]);
    expect(report.permission).toEqual({ mode: "default", origin: "backend_fallback" });
    expect(runReceiptSummary(report)).toMatchObject({
      permissionMode: "default",
      permissionOrigin: "backend_fallback",
    });

    const overrideValue = succeededStructuredReceipt(request({ permissionOverride: "bypass_approvals" }));
    const overrideReport = { kind: "dure.agent_spawn.apply", action: "apply", found: true, receipt: overrideValue };
    expect(runReceiptSummary(overrideReport)).toMatchObject({
      permissionMode: "skip_permissions",
      permissionOrigin: "override",
    });
    expect(formatAgentRun(overrideReport)).toContain("\npermission\tskip_permissions (override)\n");

    const cloudValue = succeededStructuredReceipt(request({ worktree: { kind: "cloud" } }));
    const cloudReport = { kind: "dure.agent_spawn.apply", action: "apply", found: true, receipt: cloudValue };
    expect(runReceiptSummary(cloudReport)).toMatchObject({
      permissionMode: null,
      permissionOrigin: null,
    });
    expect(formatAgentRun(cloudReport)).not.toContain("permission\t");
  });

  it("skips provider_launch_defaults.get on older backends without that capability and when fingerprints drift", async () => {
    const value = succeededNativeReceipt();
    value.plan.providerLaunchDefaults.revision = 2;
    value.plan.providerLaunchDefaults.fingerprint = FINGERPRINT_NON_EMPTY;

    const olderProfile = remoteProfile(["agent_spawn.status"]);
    const olderCalls = [];
    const olderReport = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      backend: { profile: olderProfile },
      requestBackend: async (_profile, req) => {
        olderCalls.push(req.operation);
        return backendAnswer({ schemaVersion: 1, receipt: value }, olderProfile.expected.capabilities);
      },
    });
    expect(olderCalls).toEqual(["agent_spawn.status"]);
    expect(olderReport.permission).toEqual({ mode: "default", origin: null });

    const modernProfile = remoteProfile(["agent_spawn.status", "provider_launch_defaults.get"]);
    let defaultsDeadline = null;
    const driftedReport = await collectAgentSpawnQuery({
      action: "status",
      operationId: value.operationId,
      deadlineMs: 900,
      backend: { profile: { ...modernProfile, deadlineMs: 10_000 } },
      requestBackend: async (targetProfile, req) => {
        if (req.operation === "agent_spawn.status") {
          return backendAnswer({ schemaVersion: 1, receipt: value }, modernProfile.expected.capabilities);
        }
        if (req.operation === "provider_launch_defaults.get") {
          defaultsDeadline = targetProfile.deadlineMs;
          return backendAnswer(
            {
              schemaVersion: 1,
              document: {
                schemaVersion: 1,
                revision: 3,
                defaults: { codex: { permissionMode: "require_approvals" } },
                fingerprint: FINGERPRINT_OTHER,
              },
            },
            modernProfile.expected.capabilities,
          );
        }
        throw new Error(`Unexpected operation ${req.operation}`);
      },
    });
    expect(defaultsDeadline).toBe(900);
    expect(driftedReport.complete).toBe(true);
    expect(driftedReport.permission).toEqual({ mode: "default", origin: null });
    expect(runReceiptSummary(driftedReport)).toMatchObject({
      permissionMode: "default",
      permissionOrigin: null,
    });
  });

  it("reads provider_launch_defaults once on default newAgent dure run (agent_spawn.start) and rejects stale report.permission", async () => {
    const startReceipt = succeededStructuredReceipt();
    startReceipt.plan.request.agentNameSupplied = true;
    startReceipt.plan.providerLaunchDefaults.revision = 2;
    startReceipt.plan.providerLaunchDefaults.fingerprint = FINGERPRINT_NON_EMPTY;
    const previewReceipt = {
      ...startReceipt,
      state: "applying",
      lastSequence: 1,
      completed: [],
      recovery: { kind: "continue", stage: "worktree", next_attempt: 1 },
    };
    const profile = remoteProfile([
      "agent_spawn.start.v1",
      "provider_launch_defaults.get",
    ]);
    const calls = [];
    const { report } = await collectAgentRun({
      newAgent: true,
      projectId: "dure",
      providerId: "codex",
      agentName: "codex-1",
      agentNameSupplied: true,
      prompt: "never serialize this prompt",
      idempotencyKey: "spawn-request-1",
      worktree: startReceipt.plan.request.worktree,
      backend: { profile: { ...profile, deadlineMs: 10_000 } },
      requestBackend: async (targetProfile, req) => {
        calls.push({ op: req.operation, prepareOnly: req.body?.prepareOnly, deadlineMs: targetProfile.deadlineMs });
        if (req.operation === "agent_spawn.start") {
          return backendAnswer(
            {
              schemaVersion: 1,
              receipt: req.body.prepareOnly ? previewReceipt : startReceipt,
              place: { kind: "project", path: "/repo" },
              conversation: { conversation: "conv-1", seq: 1 },
            },
            profile.expected.capabilities,
          );
        }
        if (req.operation === "provider_launch_defaults.get") {
          return backendAnswer(
            {
              schemaVersion: 1,
              document: {
                schemaVersion: 1,
                revision: 2,
                defaults: { claude: { permissionMode: "bypass_approvals" } },
                fingerprint: FINGERPRINT_NON_EMPTY,
              },
            },
            profile.expected.capabilities,
          );
        }
        throw new Error(`Unexpected operation ${req.operation}`);
      },
      warn: vi.fn(),
    });
    expect(calls.map((c) => `${c.op}:${c.prepareOnly ?? ""}`)).toEqual([
      "agent_spawn.start:true",
      "agent_spawn.start:false",
      "provider_launch_defaults.get:",
    ]);
    // Best-effort defaults read is capped to <= 2500ms even when profile deadlineMs is 10000ms.
    expect(calls[2].deadlineMs).toBe(2_500);
    expect(report.permission).toEqual({ mode: "default", origin: "backend_fallback" });

    // A mismatched caller-attached permission must fall back to verifying against plan.
    expect(
      runReceiptSummary({
        ...report,
        permission: { mode: "skip_permissions", origin: "override" },
      }),
    ).toMatchObject({
      permissionMode: "default",
      permissionOrigin: null,
    });
  });
});
