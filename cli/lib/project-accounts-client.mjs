// Read-only CLI adapter for per-project allowed account sets (#4643, #3734).
// The CLI never widens a project's account set and never starts or moves an
// agent outside it (--anyway included); only the person in the Dure app can.
import { backendCommandErrorReports } from "./backend-request-failure.mjs";
import { backendSourceSummary } from "./backend-source.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { DURE_SLUG_RULE, isDureDomainIdV1, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { boundedText, exactKeys, record } from "./contracts/wire-validation.mjs";

export const PROJECT_ACCOUNTS_CAPABILITY = "project_accounts.v1";

const SCHEMA_VERSION = 1;
const DEFAULT_DEADLINE_MS = 2_500;
const MAX_DEADLINE_MS = 10_000;
const MAX_ACCOUNTS = 256;
const MAX_OUTPUT_BYTES = 256 * 1024;

const { errorReport, backendErrorReport } = backendCommandErrorReports({
  schemaVersion: SCHEMA_VERSION,
  apiVersion: "dure.projects/v1",
  kind: "dure.projects.error",
  defaultDeadlineMs: DEFAULT_DEADLINE_MS,
  limits: {
    maxItems: MAX_ACCOUNTS,
    maxOutputBytes: MAX_OUTPUT_BYTES,
  },
});

function parseAllowedAccount(value) {
  if (
    !record(value) ||
    !Object.keys(value).every((key) => ["providerId", "accountId", "providerIdentity"].includes(key)) ||
    !boundedText(value.providerId, 64) ||
    !boundedText(value.accountId, 160) ||
    (value.providerIdentity !== undefined &&
      (typeof value.providerIdentity !== "string" || value.providerIdentity.length === 0 || value.providerIdentity.length > 256))
  ) {
    return null;
  }
  return {
    providerId: value.providerId,
    accountId: value.accountId,
    ...(value.providerIdentity !== undefined ? { providerIdentity: value.providerIdentity } : {}),
  };
}

function parseOutsideAgent(value) {
  if (
    !record(value) ||
    !exactKeys(value, ["agentId", "displayName", "providerId", "accountId"]) ||
    !isDureDomainIdV1(value.agentId) ||
    typeof value.displayName !== "string" ||
    !boundedText(value.providerId, 64) ||
    !boundedText(value.accountId, 160)
  ) {
    return null;
  }
  return {
    agentId: value.agentId,
    displayName: value.displayName,
    providerId: value.providerId,
    accountId: value.accountId,
  };
}

function parsePayload(value, projectId) {
  if (
    !record(value) ||
    value.schemaVersion !== SCHEMA_VERSION ||
    value.projectId !== projectId ||
    typeof value.restricted !== "boolean" ||
    !Array.isArray(value.accounts) ||
    value.accounts.length > MAX_ACCOUNTS ||
    !Array.isArray(value.outsideAgents)
  ) {
    return { error: "backend_projects_payload_invalid" };
  }
  if (
    value.updatedAtMs !== undefined &&
    (!Number.isSafeInteger(value.updatedAtMs) || value.updatedAtMs < 0)
  ) {
    return { error: "backend_projects_payload_invalid" };
  }
  const accounts = value.accounts.map(parseAllowedAccount);
  const outsideAgents = value.outsideAgents.map(parseOutsideAgent);
  if (accounts.some((item) => item === null) || outsideAgents.some((item) => item === null)) {
    return { error: "backend_projects_payload_invalid" };
  }
  return {
    restricted: value.restricted,
    accounts,
    outsideAgents,
    ...(Array.isArray(value.keptAccounts) && { keptAccounts: value.keptAccounts.filter((entry) =>
      boundedText(entry?.providerId, 64) && boundedText(entry.accountId, 160) &&
      Array.isArray(entry.keptFor) && entry.keptFor.every(isDureDomainIdV1)) }),
    ...(value.updatedAtMs !== undefined ? { updatedAtMs: value.updatedAtMs } : {}),
  };
}

export async function collectProjectAccounts({
  projectId,
  backend,
  deadlineMs = DEFAULT_DEADLINE_MS,
  requestBackend = performBackendProfileRequest,
  verbose = false,
} = {}) {
  const startedAt = Date.now();
  const problem = !isDureSlugV1(projectId)
    ? `${JSON.stringify(projectId ?? "")} is not a project ID (${DURE_SLUG_RULE}), and no project of that name was found. dure projects list shows the projects there are.`
    : !Number.isSafeInteger(deadlineMs) || deadlineMs < 1 || deadlineMs > MAX_DEADLINE_MS
      ? `--deadline-ms is a whole number from 1 to ${MAX_DEADLINE_MS}.`
      : null;
  if (problem) {
    return errorReport("accounts", "backend_projects_request_invalid", Date.now(), 0, {
      deadlineMs: DEFAULT_DEADLINE_MS,
      message: problem,
    });
  }
  const profile = backend?.profile;
  if (backend?.error || !profile) {
    return backendErrorReport("accounts", backend?.error, profile, startedAt, deadlineMs);
  }
  let response;
  try {
    response = await requestBackend(
      profile,
      {
        operation: "project_accounts.get",
        requiredCapabilities: [PROJECT_ACCOUNTS_CAPABILITY],
        body: { schemaVersion: SCHEMA_VERSION, projectId },
      },
      {
        ...backend.transportOptions,
        deadlineMs,
        maxResponseBytes: MAX_OUTPUT_BYTES,
      },
    );
  } catch (error) {
    return backendErrorReport("accounts", error, profile, startedAt, deadlineMs);
  }
  const parsed = parsePayload(response.result, projectId);
  const observedAtMs = Date.now();
  const durationMs = Math.max(0, observedAtMs - startedAt);
  if (parsed.error) {
    return errorReport("accounts", parsed.error, observedAtMs, durationMs, {
      deadlineMs,
      profileId: profile.id,
    });
  }
  return {
    schemaVersion: SCHEMA_VERSION,
    apiVersion: "dure.projects/v1",
    kind: "dure.projects.accounts",
    complete: true,
    observedAtMs,
    durationMs,
    source: {
      kind: "backend_profile",
      appDaemonRequired: false,
      profileId: profile.id,
      transport: profile.transport.kind,
      backend: backendSourceSummary(response.backend, { verbose }),
    },
    limits: {
      deadlineMs,
      maxItems: MAX_ACCOUNTS,
      maxOutputBytes: MAX_OUTPUT_BYTES,
    },
    projectId,
    ...parsed,
  };
}

export function projectAccountsExitCode(report) {
  return report.kind === "dure.projects.error" ? 2 : 0;
}

export function formatProjectAccounts(report) {
  if (report.kind === "dure.projects.error") {
    if (report.error.code === "backend_projects_request_invalid" && report.error.message) {
      return report.error.message;
    }
    return (
      `Dure project accounts unavailable: ${report.error.remoteCode ?? report.error.code}` +
      (report.error.message ? `\n${report.error.message}` : "")
    );
  }
  const lines = [];
  if (!report.restricted) {
    lines.push(
      `Project ${report.projectId} has no allowed account set (any account may be used, subject to recovery groups and same-organization rules).`,
    );
  } else if (report.accounts.length === 0) {
    lines.push(`Project ${report.projectId} allows no accounts (empty account set).`);
  } else {
    lines.push("PROVIDER\tACCOUNT");
    for (const entry of report.accounts) {
      lines.push(`${entry.providerId}\t${entry.accountId}`);
    }
  }
  for (const entry of report.keptAccounts ?? []) {
    lines.push(entry.keptFor.length ? entry.accountId + " is kept for " + entry.keptFor.join(", ") + "."
      : entry.accountId + " has an unreadable keep list.");
  }
  if (report.outsideAgents.length > 0) {
    lines.push("");
    lines.push("Running outside this set (not stopped or moved):");
    lines.push("AGENT\tNAME\tPROVIDER\tACCOUNT");
    for (const agent of report.outsideAgents) {
      lines.push(`${agent.agentId}\t${agent.displayName}\t${agent.providerId}\t${agent.accountId}`);
    }
  }
  return lines.join("\n");
}

export async function runProjectAccountsCommand({
  projectId,
  backend,
  opts,
  wholeProjectId,
  projectErrorReport,
}) {
  const shown = await wholeProjectId(projectId, { backend });
  const report = shown.error
    ? projectErrorReport("accounts", shown.error.code, Date.now(), 0, shown.error)
    : await collectProjectAccounts({
        projectId: shown.projectId,
        backend,
        deadlineMs: opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
        verbose: opts.verbose === true,
      });
  process.stdout.write((opts.json ? JSON.stringify(report) : formatProjectAccounts(report)) + "\n");
  process.exitCode = projectAccountsExitCode(report);
}
