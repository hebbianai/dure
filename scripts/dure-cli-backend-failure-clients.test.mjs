import { describe, expect, it } from "vitest";
import { agentSpawnQueryExitCode, collectAgentSpawnQuery } from "../cli/lib/agent-spawn-query.mjs";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { LocalBackendError } from "../cli/lib/local-backend-error.mjs";
import { collectProjectCommand, formatProjectCommand } from "../cli/lib/project-client.mjs";
import { collectProviderLaunchDefaults } from "../cli/lib/provider-launch-defaults.mjs";
import { collectScheduleCommand } from "../cli/lib/schedule-client.mjs";
import { collectSessionRead } from "../cli/lib/session-read.mjs";
import { formatAgentSpawnQuery } from "../cli/lib/spawn-receipt-text.mjs";
import { projectRootRefusal } from "../cli/lib/project-root-refusal.mjs";

it("directs Windows users to the main window for a shared project", () => {
  expect(projectRootRefusal("backend_project_root_writable_by_others", undefined, "win32")).toEqual({
    disposition: "terminal",
    message: "To use a folder other accounts can change, choose it in Dure’s main window.",
  });
});

it.each(["darwin", "linux"])("keeps the folder permission advice on %s", (platform) => {
  expect(projectRootRefusal("backend_project_root_writable_by_others", undefined, platform).message)
    .toContain("chmod go-w <project-folder>");
});

function backend() {
  return {
    profile: { id: "remote-a", transport: { kind: "ssh" } },
  };
}

const clients = [
  {
    name: "session read",
    kind: "dure.sessions.error",
    action: "read",
    collect: ({ selectedBackend, requestBackend }) =>
      collectSessionRead({
        backend: selectedBackend,
        requestBackend,
        sessionId: "session-1",
        workspaceId: "workspace-1",
      }),
  },
  {
    name: "schedule list",
    kind: "dure.schedules.error",
    action: "list",
    collect: ({ selectedBackend, requestBackend }) =>
      collectScheduleCommand({
        action: "list",
        backend: selectedBackend,
        requestBackend,
      }),
  },
  {
    name: "project list",
    kind: "dure.projects.error",
    action: "list",
    collect: ({ selectedBackend, requestBackend }) =>
      collectProjectCommand({
        action: "list",
        backend: selectedBackend,
        requestBackend,
      }),
  },
  {
    name: "agent spawn status",
    kind: "dure.agent_spawn.error",
    action: "status",
    collect: ({ selectedBackend, requestBackend }) =>
      collectAgentSpawnQuery({
        action: "status",
        operationId: "operation-1",
        backend: selectedBackend,
        requestBackend,
      }),
  },
  {
    name: "provider launch defaults",
    kind: "dure.provider_launch_defaults.error",
    action: "get",
    collect: ({ selectedBackend, requestBackend }) =>
      collectProviderLaunchDefaults({
        action: "get",
        backend: selectedBackend,
        requestBackend,
      }),
  },
];

it.each([
  "provider_executable_not_found",
  "provider_executable_not_executable",
  "provider_executable_lookup_failed",
  "provider_executable_path_missing",
  "future_reason",
  "constructor",
])("projects setup evidence %s without copying private backend text", async (reasonCode) => {
  const report = await collectAgentSpawnQuery({
    action: "apply",
    operationId: "operation-1",
    planToken: `sha256:${"a".repeat(64)}`,
    expectedLastSequence: 1,
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_unavailable",
          reasonCode,
          disposition: "retry_same",
          message: "private /Users/someone/provider",
        },
      });
    },
  });
  expect(report.error.reasonCode).toBe(reasonCode);
  expect(report.error.message.includes("Install")).toBe(reasonCode === "provider_executable_not_found");
  expect(formatAgentSpawnQuery(report)).toContain(report.error.message);
  expect(formatAgentSpawnQuery(report)).toContain("agent_spawn_provider_unavailable");
  expect(agentSpawnQueryExitCode(report)).toBe(2);
  expect(JSON.stringify(report)).not.toContain("/Users/someone");
});

it.each([
  ["provider_runtime_integration_unavailable", "Open the Dure app on that host once if it can run there"],
  ["provider_executable_unavailable", "Install the selected provider"],
  ["future_check", "Provider preflight check failed on the execution host: future_check."],
  ["constructor", "Provider preflight check failed on the execution host: constructor."],
])("names the refused provider preflight check %s", async (reasonCode, guidance) => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId: "codex",
    agentName: "codex-1",
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "project_root" },
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_preflight_failed",
          reasonCode,
          disposition: "retry_same",
          message: "private /Users/someone/provider",
        },
      });
    },
  });
  expect(report.error).toMatchObject({ remoteCode: "agent_spawn_provider_preflight_failed", reasonCode });
  expect(report.error.message).toContain(guidance);
  expect(formatAgentSpawnQuery(report)).toContain("agent_spawn_provider_preflight_failed");
  expect(formatAgentSpawnQuery(report)).toContain(guidance);
  expect(agentSpawnQueryExitCode(report)).toBe(2);
  expect(JSON.stringify(report)).not.toContain("/Users/someone");
});

it("says that a setup command needs Git for Windows", async () => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId: "codex",
    agentName: "codex-1",
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "dedicated", branch: "agent/codex-1" },
    setupCommand: "npm ci",
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "agent_spawn_setup_git_for_windows_missing", disposition: "terminal" },
      });
    },
  });
  expect(report.error.message).toBe(
    "Git for Windows is missing, so install it to run this command. Nothing was started.",
  );
  expect(agentSpawnQueryExitCode(report)).toBe(2);
});

it("says a Run's branch already exists instead of leaving the refusal bare", async () => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId: "codex",
    agentName: "codex-1",
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "dedicated", branch: "agent/codex-1" },
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_worktree_branch_exists",
          disposition: "terminal",
          message: "private /Users/someone/repo",
        },
      });
    },
  });
  expect(report.error).toMatchObject({ remoteCode: "agent_spawn_worktree_branch_exists", disposition: "terminal" });
  expect(report.error.message).toContain("The branch already exists in this project, so nothing was started.");
  expect(report.error.message).toContain("--branch");
  expect(formatAgentSpawnQuery(report)).toContain("agent_spawn_worktree_branch_exists");
  expect(formatAgentSpawnQuery(report)).toContain(report.error.message);
  expect(agentSpawnQueryExitCode(report)).toBe(2);
  expect(JSON.stringify(report)).not.toContain("/Users/someone");
});

describe.each([
  {
    name: "project register",
    collect: (requestBackend) => collectProjectCommand({
      action: "register",
      projectId: "work",
      projectPath: "/home/someone/work",
      displayName: "Work",
      backend: backend(),
      requestBackend,
    }),
    format: formatProjectCommand,
  },
  {
    name: "agent spawn preview",
    collect: (requestBackend) => collectAgentSpawnQuery({
      action: "preview",
      projectId: "work",
      providerId: "codex",
      agentName: "codex-1",
      idempotencyKey: "spawn-request-1",
      worktree: { kind: "project_root" },
      backend: backend(),
      requestBackend,
    }),
    format: formatAgentSpawnQuery,
  },
])("$name project root refusal", ({ collect, format }) => {
  it.each([
    ["backend_project_root_writable_by_others", process.platform === "win32" ? "choose it in Dure’s main window" : "chmod go-w <project-folder>"],
    ["backend_project_root_unsafe", "a directory you own"],
  ])("explains %s as a terminal folder fix", async (remoteCode, advice) => {
    const report = await collect(async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: remoteCode, disposition: "retry_same", message: "private /home/someone/work" },
      });
    });
    expect(report.error).toMatchObject({ remoteCode, disposition: "terminal" });
    expect(report.error.message).toContain(advice);
    expect(format(report)).toContain(remoteCode);
    expect(format(report)).toContain(report.error.message);
    expect(JSON.stringify(report)).not.toContain("/home/someone");
  });

  it("names the account that a backend on Windows counts", async () => {
    const refuse = (otherAccount) => collect(async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: remoteRefusalDetails(backend().profile, {
          code: "backend_project_root_writable_by_others",
          message: "private /home/someone/work",
          details: { disposition: "terminal", otherAccount },
        }),
      });
    });
    const report = await refuse("second");
    expect(report.error).toMatchObject({ disposition: "terminal", otherAccount: "second" });
    expect(report.error.message).toContain("“second” can sign in to this computer");
    expect(format(report)).toContain(report.error.message);
    expect(JSON.stringify(report)).not.toContain("/home/someone");
    expect((await refuse("two\nlines")).error).not.toHaveProperty("otherAccount");
  });
});

it.each(["preview", "apply"])("says how to learn the refused check when the backend names none on %s", async (action) => {
  // Backends before 0.2.58 refuse a provider plan with the bare code.
  const report = await collectAgentSpawnQuery({
    ...(action === "preview"
      ? {
          action,
          projectId: "dure",
          providerId: "claude",
          agentName: "claude-1",
          idempotencyKey: "spawn-request-1",
          worktree: { kind: "dedicated", branch: "agent/claude-1" },
        }
      : {
          action,
          operationId: "operation-1",
          planToken: `sha256:${"a".repeat(64)}`,
          expectedLastSequence: 1,
        }),
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_preflight_failed",
          disposition: "retry_same",
          message: "private /Users/someone/provider",
        },
      });
    },
  });
  expect(report.error).toMatchObject({ remoteCode: "agent_spawn_provider_preflight_failed", disposition: "retry_same" });
  expect(report.error).not.toHaveProperty("reasonCode");
  expect(report.error.message).toContain("did not name the failed check");
  expect(report.error.message).toContain("Update Dure on that host");
  expect(formatAgentSpawnQuery(report)).toContain(report.error.message);
  expect(agentSpawnQueryExitCode(report)).toBe(2);
  expect(JSON.stringify(report)).not.toContain("/Users/someone");
});

it.each([
  [
    "integration_document_missing",
    "managed-provider-integrations-v1.json",
    "Failed check: integration_document_missing for managed-provider-integrations-v1.json in that host's Dure home " +
      "(neither a Dure app nor the backend has published it). dure doctor on that host reports the same check.",
  ],
  [
    "integration_provider_unpublished",
    "channels/dev-a1/managed-provider-integrations-v1.json",
    "Failed check: integration_provider_unpublished for channels/dev-a1/managed-provider-integrations-v1.json " +
      "in that host's Dure home (it does not list this provider).",
  ],
  [
    "integration_future_check",
    undefined,
    "Failed check: integration_future_check for managed-provider-integrations-v1.json in that host's Dure home. " +
      "dure doctor on that host reports the same check.",
  ],
])("names the unmet integration requirement %s and its document", async (requirement, integrationFile, named) => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId: "claude",
    agentName: "claude-1",
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "dedicated", branch: "agent/claude-1" },
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_preflight_failed",
          reasonCode: "provider_runtime_integration_unavailable",
          requirement,
          ...(integrationFile === undefined ? {} : { integrationFile }),
          disposition: "retry_same",
        },
      });
    },
  });
  expect(report.error).toMatchObject({
    reasonCode: "provider_runtime_integration_unavailable",
    requirement,
    ...(integrationFile === undefined ? {} : { integrationFile }),
  });
  expect(report.error.message).toContain(named);
  expect(report.error.message).toContain("Open the Dure app on that host once");
  // Updating helps only where no document exists: the backend never adds to an app's.
  expect(report.error.message.includes("The backend of this Dure release publishes each provider's integration when it starts"))
    .toBe(requirement === "integration_document_missing");
  expect(formatAgentSpawnQuery(report)).toContain(named);
});

it.each([
  ["codex", { file: "~/.codex/config.toml", problem: "invalid" },
    "it couldn't set up Codex's terminal integration because of ~/.codex/config.toml on that host: it isn't valid TOML, or its notify isn't a list of strings."],
  ["codex", { file: "~/.codex/config.toml", problem: "unreadable" },
    "because of ~/.codex/config.toml on that host: it can't be read."],
  ["pi", { file: "managed-backend-hooks", problem: "unsafe" },
    "it couldn't set up Pi's terminal integration because of managed-backend-hooks in that host's Dure home: it must be a directory owned by this user and closed to others."],
  ["claude", { file: "managed-claude-backend-hook.sh", problem: "unwritable" },
    "it couldn't set up Claude Code's terminal integration because of managed-claude-backend-hook.sh in that host's Dure home: it can't be written."],
  ["codex", { file: "~/.codex/config.toml", problem: "future_problem" },
    "because of ~/.codex/config.toml on that host: it couldn't be used."],
  ["claude", { file: "managed-claude-backend-hook.sh", problem: "invalid" },
    "because of managed-claude-backend-hook.sh in that host's Dure home: it couldn't be used."],
])("names the file the backend left %s out for: %j", async (providerId, integrationFault, named) => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId,
    agentName: `${providerId}-1`,
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "dedicated", branch: `agent/${providerId}-1` },
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_preflight_failed",
          reasonCode: "provider_runtime_integration_unavailable",
          requirement: "integration_provider_unpublished",
          integrationFault,
          disposition: "retry_same",
        },
      });
    },
  });
  expect(report.error.integrationFault).toEqual(integrationFault);
  expect(report.error.message).toContain(named);
  expect(report.error.message).not.toMatch(/future_problem|invalid/);
  expect(report.error.message).toContain("Fix that, then restart the backend there. Then retry this request.");
  // The file is the reason, so no other one is offered beside it.
  expect(report.error.message).not.toMatch(/Failed check|its log says why|Open the Dure app/);
  expect(formatAgentSpawnQuery(report)).toContain(named);
});

it.each([
  ["claude", undefined, true],
  ["claude", "integration_document_missing", true],
  ["codex", "integration_document_missing", true],
  ["codex", undefined, true],
  ["pi", "integration_document_missing", true],
  ["gemini", "integration_provider_unpublished", true],
  ["qwen-code", "integration_provider_unpublished", true],
  ["codex", "integration_provider_unpublished", true],
  ["claude", "integration_provider_unpublished", false],
  ["pi", "integration_reference_unavailable", false],
  ["opencode", "integration_document_missing", false],
])("says a current backend publishes the integration of %s (requirement %s): %s", async (providerId, requirement, said) => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId,
    agentName: `${providerId}-1`,
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "dedicated", branch: `agent/${providerId}-1` },
    interactionPreference: "native_cli",
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_preflight_failed",
          reasonCode: "provider_runtime_integration_unavailable",
          ...(requirement === undefined ? {} : { requirement }),
          disposition: "retry_same",
        },
      });
    },
  });
  expect(report.error.message.includes(
    "The backend of this Dure release publishes each provider's integration when it starts: update Dure on that host, " +
      "or restart its backend if it already runs this release.",
  )).toBe(said);
  expect(report.error.message.includes("A backend that cannot read the Codex config there leaves Codex out"))
    .toBe(said && providerId === "codex");
  expect(report.error.message.includes("A backend that cannot write its hooks directory there leaves this provider out"))
    .toBe(said && !["claude", "codex"].includes(providerId));
  // Doctor checks only Claude's and Codex's integrations.
  expect(report.error.message.includes("dure doctor on that host reports the same check"))
    .toBe(requirement !== undefined && ["claude", "codex"].includes(providerId));
  expect(report.error.message).toContain("run it with --runtime chat");
});

it.each([
  ["a terminal preference", { interactionPreference: "native_cli" }, ["run it with --runtime chat"]],
  ["a setup command", { setupCommand: "pnpm install" }, ["remove --setup-command"]],
  ["both", { interactionPreference: "native_cli", setupCommand: "pnpm install" }, ["remove --setup-command", "run it with --runtime chat"]],
])("says how to reach chat instead of opening an app for %s", async (_label, selection, steps) => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId: "claude",
    agentName: "claude-1",
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "dedicated", branch: "agent/claude-1" },
    ...selection,
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_preflight_failed",
          reasonCode: "provider_runtime_integration_unavailable",
          disposition: "retry_same",
        },
      });
    },
  });
  expect(report.error.reasonCode).toBe("provider_runtime_integration_unavailable");
  for (const step of steps) expect(report.error.message).toContain(step);
  expect(report.error.message).not.toMatch(/(open|start) the Dure app/i);
});

it("does not offer chat for a conversation resume, which needs the terminal", async () => {
  const report = await collectAgentSpawnQuery({
    action: "preview",
    projectId: "dure",
    providerId: "claude",
    agentName: "claude-1",
    idempotencyKey: "spawn-request-1",
    worktree: { kind: "project_root" },
    interactionPreference: "native_cli",
    providerConversationRef: "0123456789abcdef0123456789abcdef",
    backend: backend(),
    requestBackend: async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "agent_spawn_provider_preflight_failed",
          reasonCode: "provider_runtime_integration_unavailable",
          disposition: "retry_same",
        },
      });
    },
  });
  expect(report.error.reasonCode).toBe("provider_runtime_integration_unavailable");
  expect(report.error.message).toContain("Open the Dure app on that host once");
  expect(report.error.message).not.toContain("--runtime chat");
});

describe.each(clients)("$name backend failure projection", ({ action, collect, kind }) => {
  it("preserves the recovering receipt", async () => {
    const report = await collect({
      selectedBackend: { error: new LocalBackendError("recovering") },
    });
    expect(report).toMatchObject({
      kind,
      action,
      error: { code: "recovering", status: "recovering", retryable: true },
    });
    expect(report.error).not.toHaveProperty("profileId");
  });

  it("preserves the CLI update action", async () => {
    const report = await collect({
      selectedBackend: { error: new LocalBackendError("cli_update_required") },
    });
    expect(report).toMatchObject({
      kind,
      action,
      error: {
        code: "cli_update_required",
        status: "cli_update_required",
        retryable: false,
        action: {
          label: "Update Dure App",
          command: "dure install --global",
        },
      },
    });
    expect(report.error).not.toHaveProperty("profileId");
  });

  it("preserves an exact backend profile error", async () => {
    const report = await collect({
      selectedBackend: {
        error: new BackendProfileError("backend_profiles_selection_not_found"),
      },
    });
    expect(report).toMatchObject({
      kind,
      action,
      error: { code: "backend_profiles_selection_not_found" },
    });
    expect(report.error).not.toHaveProperty("profileId");
  });

  it("preserves validated remote transport details", async () => {
    const error = new BackendTransportError("backend_transport_remote_error", {
      details: {
        capability: "sessions.read",
        code: "remote_busy",
        disposition: "retry_same",
      },
    });
    const report = await collect({
      selectedBackend: backend(),
      requestBackend: async () => {
        throw error;
      },
    });
    expect(report).toMatchObject({
      kind,
      action,
      error: {
        code: "backend_transport_remote_error",
        capability: "sessions.read",
        profileId: "remote-a",
        remoteCode: "remote_busy",
        disposition: "retry_same",
      },
    });
  });
});
