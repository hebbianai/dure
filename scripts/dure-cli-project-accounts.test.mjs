import { describe, expect, it } from "vitest";
import { collectAgentProjectMove } from "../cli/lib/agent-project-move-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport-error.mjs";
import {
  collectProjectAccounts,
  formatProjectAccounts,
  PROJECT_ACCOUNTS_CAPABILITY,
  projectAccountsExitCode,
} from "../cli/lib/project-accounts-client.mjs";
import { PROJECTS_COMMANDS } from "../cli/lib/projects-commands-help.mjs";
import { collectRunAccountSwitch } from "../cli/lib/run-account-switch.mjs";
import { here, placeLine } from "../cli/lib/run-place.mjs";

const remoteError = (code, remoteMessage, extra = {}) =>
  new BackendTransportError("backend_transport_remote_error", {
    details: { code, remoteMessage, ...extra },
  });

const BACKEND_PROFILE = {
  id: "local",
  transport: { kind: "local" },
  expected: {
    capabilities: [
      PROJECT_ACCOUNTS_CAPABILITY,
      "agent_runtime.project_move.preview.v1",
      "agent_runtime.project_move.apply.v1",
    ],
  },
};

const BACKEND_INFO = {
  backendId: "backend-1",
  generation: "gen-1",
  protocol: { major: 1, minor: 0 },
  capabilities: [PROJECT_ACCOUNTS_CAPABILITY],
};

describe("dure projects accounts (read-only)", () => {
  it("formats unrestricted, empty, and restricted sets with outsideAgents", async () => {
    const requestBackend = async (_profile, request) => {
      expect(request.operation).toBe("project_accounts.get");
      expect(request.requiredCapabilities).toEqual([PROJECT_ACCOUNTS_CAPABILITY]);
      if (request.body.projectId === "proj-free") {
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            projectId: "proj-free",
            restricted: false,
            accounts: [],
            outsideAgents: [],
          },
        };
      }
      if (request.body.projectId === "proj-empty") {
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            projectId: "proj-empty",
            restricted: true,
            accounts: [],
            updatedAtMs: 100,
            outsideAgents: [],
          },
        };
      }
      return {
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          projectId: "proj-co",
          restricted: true,
          accounts: [
            { providerId: "claude", accountId: "work-1", providerIdentity: '["u1","org1"]' },
          ],
          updatedAtMs: 200,
          outsideAgents: [
            {
              agentId: "agent-1",
              displayName: "Leftover agent",
              providerId: "claude",
              accountId: "personal-1",
            },
          ],
        },
      };
    };

    const free = await collectProjectAccounts({
      projectId: "proj-free",
      backend: { profile: BACKEND_PROFILE },
      requestBackend,
    });
    expect(projectAccountsExitCode(free)).toBe(0);
    expect(free.restricted).toBe(false);
    expect(formatProjectAccounts(free)).toContain("has no allowed account set");

    const empty = await collectProjectAccounts({
      projectId: "proj-empty",
      backend: { profile: BACKEND_PROFILE },
      requestBackend,
    });
    expect(projectAccountsExitCode(empty)).toBe(0);
    expect(empty.restricted).toBe(true);
    expect(formatProjectAccounts(empty)).toContain("allows no accounts (empty account set)");

    const co = await collectProjectAccounts({
      projectId: "proj-co",
      backend: { profile: BACKEND_PROFILE },
      requestBackend,
    });
    expect(projectAccountsExitCode(co)).toBe(0);
    const formatted = formatProjectAccounts(co);
    expect(formatted).toContain("claude\twork-1");
    expect(formatted).toContain("Running outside this set (not stopped or moved):");
    expect(formatted).toContain("agent-1\tLeftover agent\tclaude\tpersonal-1");
  });

  it("reports unreadable project account records cleanly", async () => {
    const requestBackend = async () => {
      throw remoteError("project_accounts_unreadable", "record corrupt", {
        disposition: "retry_same",
      });
    };
    const report = await collectProjectAccounts({
      projectId: "proj-bad",
      backend: { profile: BACKEND_PROFILE },
      requestBackend,
    });
    expect(projectAccountsExitCode(report)).toBe(2);
    expect(report.error.remoteCode).toBe("project_accounts_unreadable");
    expect(formatProjectAccounts(report)).toContain("project_accounts_unreadable");
  });

  it("documents accounts, known limit, and not-covered scope in projects help", () => {
    const accountsNote = PROJECTS_COMMANDS.notes.find((note) =>
      note.about?.includes("accounts"),
    );
    expect(accountsNote?.text).toContain("doesn't protect against a");
    expect(accountsNote?.text).toContain("provider's passing error");
    expect(accountsNote?.text).toContain("sends text to an agent of another project");
    expect(accountsNote?.text).toContain("--anyway");
  });

  it("explains project_accounts reason in cloud placeLine instead of room", () => {
    const line = placeLine(
      {
        context: {
          providerId: "codex",
          executionProfile: { kind: "credential_reference", reference_id: "acc-b" },
          backend: { profile: BACKEND_PROFILE },
        },
        destination: here({ reason: "project_accounts" }),
      },
      { receipt: { plan: { request: { executionProfile: { kind: "credential_reference", reference_id: "acc-b" } } } } },
    );
    expect(line).toContain("this project's allowed account set doesn't allow a cloud account");
  });
});

describe("CLI switch and project move refusals under project account sets", () => {
  it.each(["not allowed", "Personal is kept for notes."])("refuses switch-account even with --anyway when backend enforces project_accounts_not_allowed (%s)", async (reason) => {
    const requestBackend = async (_profile, request) => {
      if (request.operation === "provider_recovery.get") {
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            policy: null,
            goOnWith: [],
            profiles: [
              {
                schemaVersion: 1,
                providerId: "claude",
                referenceId: "personal-1",
                credentialGeneration: "gen-p1",
              },
            ],
            signedOut: [],
            agentRan: [],
            selectedAccounts: [],
            ownConversations: [],
            blockedProfiles: [],
            names: [{ credentialGeneration: "gen-p1", name: "Personal" }],
          },
        };
      }
      if (request.operation === "agent_runtime.transition") {
        throw remoteError("project_accounts_not_allowed", reason);
      }
      throw new Error(`unexpected operation ${request.operation}`);
    };

    const report = await collectRunAccountSwitch({
      run: { agentId: "agent-1", providerId: "claude" },
      observation: {
        state: "stable",
        receipt: {
          agentId: "agent-1",
          providerId: "claude",
          selectionRevision: 1,
          providerConversationRef: "conv-1",
          executionProfile: {
            kind: "credential_reference",
            reference_id: "work-1",
            credential_generation: "gen-w1",
          },
          authority: { interactionProfile: "structured_protocol" },
        },
      },
      account: "personal-1",
      confirmRestart: true,
      anyway: true,
      backend: { profile: BACKEND_PROFILE },
      requestBackend,
    });
    expect(report.ok).toBe(false);
    expect(report.state).toBe("refused");
    expect(report.error.remoteCode).toBe("project_accounts_not_allowed");
    if (reason !== "not allowed") {
      expect(report.error.message).toBe(reason);
      return;
    }
    expect(report.error.message).toContain("--anyway cannot bypass");
    expect(report.error.message).toContain("Only the person in the Dure app");
  });

  it("refuses project move when target widens the project's account set", async () => {
    const requestBackend = async (_profile, request) => {
      if (request.operation === "agent_runtime.project_move.preview.v1") {
        throw remoteError("project_accounts_move_widens", "widens");
      }
      throw new Error(`unexpected operation ${request.operation}`);
    };
    const report = await collectAgentProjectMove({
      agentId: "agent-1",
      projectId: "proj-wide",
      projectSelector: "proj-wide",
      confirmRestart: false,
      backend: { profile: BACKEND_PROFILE },
      requestBackend,
    });
    expect(report.ok).toBe(false);
    expect(report.state).toBe("refused");
    expect(report.error.remoteCode).toBe("project_accounts_move_widens");
    expect(report.error.message).toContain("Only the person in the Dure app");
  });
});

it("shows which entry is kept without rewriting the returned set", async () => {
  const account = { providerId: "claude", accountId: "work" };
  const report = await collectProjectAccounts({
    projectId: "cedar",
    backend: { profile: BACKEND_PROFILE },
    requestBackend: async () => ({
      backend: BACKEND_INFO,
      result: {
        schemaVersion: 1, projectId: "cedar", restricted: true, accounts: [account],
        outsideAgents: [], keptAccounts: [{ ...account, keptFor: ["notes"] }],
      },
    }),
  });
  expect(formatProjectAccounts(report)).toContain("work is kept for notes.");
  expect(report.keptAccounts[0].accountId).toBe("work");
});

it.each([
  ["occurrences", { action: "occurrences" }],
  ["inspect", { action: "inspect", idempotencyKey: "run" }],
])("asks for and reads the keep that stopped a scheduled run: %s", async (action, command) => {
  const { collectScheduleCommand, formatScheduleCommand } = await import("../cli/lib/schedule-client.mjs");
  const run = {
    schemaVersion: 2, scheduleId: "daily", scheduleRevision: 1, trigger: { kind: "manual" }, idempotencyKey: "run",
    launchState: "failed", errorCode: "project_accounts_not_allowed", createdAtMs: 1, updatedAtMs: 1,
  };
  const ask = async (capabilities, accountKeep) => {
    let named;
    const report = await collectScheduleCommand({
      ...command,
      backend: { profile: { ...BACKEND_PROFILE, expected: { capabilities } } },
      requestBackend: async (_profile, request) => {
        named = request.requiredCapabilities.includes("account_keeps.v1");
        const occurrence = accountKeep ? { ...run, accountKeep } : run;
        return { backend: { id: "local" }, result: action === "inspect"
          ? { schemaVersion: 1, occurrence, resultMarkdown: null }
          : { schemaVersion: 1, occurrences: [occurrence] } };
      },
    });
    return { named, report };
  };
  const current = await ask(["account_keeps.v1"], { account: "Work", keptFor: ["notes"] });
  expect(current.named).toBe(true);
  expect(formatScheduleCommand(current.report)).toContain("Work is kept for notes.");
  const older = await ask([]);
  expect(older.named).toBe(false);
  expect(older.report.error).toBeUndefined();
  const odd = await ask(["account_keeps.v1"], { account: "Work", keptFor: "notes" });
  expect(odd.report.error.code).toBe("backend_schedule_payload_invalid");
});

it("reports a keep when moving an agent to a different project", async () => {
  const reason = "Personal is kept for notes.";
  const report = await collectAgentProjectMove({
    agentId: "agent-1",
    projectId: "cedar",
    projectSelector: "cedar",
    confirmRestart: false,
    backend: { profile: BACKEND_PROFILE },
    requestBackend: async () => {
      throw remoteError("project_accounts_not_allowed", reason);
    },
  });
  expect(report.state).toBe("refused");
  expect(report.error.message).toBe(reason);
});
