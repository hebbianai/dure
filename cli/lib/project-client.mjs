import { backendCommandErrorReports } from "./backend-request-failure.mjs";
import { backendSourceSummary } from "./backend-source.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { DURE_SLUG_RULE, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { boundedText, exactKeys, record } from "./contracts/wire-validation.mjs";
import { validProjectPath } from "./project-contract.mjs";
import { projectRootRefusal } from "./project-root-refusal.mjs";
import { shortIds } from "./short-id.mjs";

const PROJECT_CLIENT_SCHEMA_VERSION = 1;
const DEFAULT_PROJECT_COMMAND_DEADLINE_MS = 2_500;
const MAX_PROJECT_COMMAND_DEADLINE_MS = 10_000;
const MAX_PROJECT_COMMAND_ITEMS = 128;
const MAX_PROJECT_COMMAND_OUTPUT_BYTES = 256 * 1024;

const ROOT_IDENTITY = /^root_[a-f0-9]{32}$/;
const REPOSITORY_IDENTITY = /^repo_[a-f0-9]{32}$/;

function project(value) {
  if (
    !exactKeys(value, ["id", "displayName", "rootId", "repositoryId"]) ||
    !isDureSlugV1(value.id) ||
    !boundedText(value.displayName, 256) ||
    !ROOT_IDENTITY.test(value.rootId) ||
    !REPOSITORY_IDENTITY.test(value.repositoryId)
  ) {
    return null;
  }
  return {
    id: value.id,
    displayName: value.displayName,
    rootId: value.rootId,
    repositoryId: value.repositoryId,
  };
}

function backendPayload(value, action, projectId) {
  if (!record(value) || value.schemaVersion !== PROJECT_CLIENT_SCHEMA_VERSION) {
    return { error: "backend_projects_payload_invalid" };
  }
  if (action === "list") {
    if (
      !exactKeys(value, ["schemaVersion", "complete", "projects"]) ||
      value.complete !== true ||
      !Array.isArray(value.projects) ||
      value.projects.length > MAX_PROJECT_COMMAND_ITEMS
    ) {
      return { error: "backend_projects_payload_invalid" };
    }
    const projects = value.projects.map(project);
    if (
      projects.some((item) => item === null) ||
      projects.some((item, index) => index > 0 && projects[index - 1].id >= item.id)
    ) {
      return { error: "backend_projects_payload_invalid" };
    }
    return { projects };
  }
  if (!exactKeys(value, ["schemaVersion", "project"])) {
    return { error: "backend_projects_payload_invalid" };
  }
  const selected = project(value.project);
  if (!selected || selected.id !== projectId) {
    return { error: "backend_project_identity_mismatch" };
  }
  return { projects: [selected] };
}

const { errorReport, backendErrorReport } = backendCommandErrorReports({
  schemaVersion: PROJECT_CLIENT_SCHEMA_VERSION,
  apiVersion: "dure.projects/v1",
  kind: "dure.projects.error",
  defaultDeadlineMs: DEFAULT_PROJECT_COMMAND_DEADLINE_MS,
  limits: {
    maxItems: MAX_PROJECT_COMMAND_ITEMS,
    maxOutputBytes: MAX_PROJECT_COMMAND_OUTPUT_BYTES,
  },
});

export { errorReport as projectErrorReport };

function withRootRefusal(detail) {
  return { ...detail, ...projectRootRefusal(detail.remoteCode) };
}

export async function collectProjectCommand({
  action,
  projectId,
  projectPath,
  displayName,
  backend,
  deadlineMs = DEFAULT_PROJECT_COMMAND_DEADLINE_MS,
  maxListDeadlineMs = MAX_PROJECT_COMMAND_DEADLINE_MS,
  requestBackend = performBackendProfileRequest,
  verbose = false,
} = {}) {
  const startedAt = Date.now();
  const maxDeadlineMs = action === "list" ? maxListDeadlineMs : MAX_PROJECT_COMMAND_DEADLINE_MS;
  // What is wrong with the command's own input, so that the next try is right.
  // A name that selected no project reaches `show` as typed.
  const problem = !["list", "register", "show"].includes(action) ? "Unknown project command."
    : action === "register" && !isDureSlugV1(projectId) ? `A project ID is ${DURE_SLUG_RULE}.`
    : action === "show" && !isDureSlugV1(projectId)
      ? `${JSON.stringify(projectId ?? "")} is not a project ID, and no project of that name was found. dure projects list shows the projects there are.`
    : action === "register" && !validProjectPath(projectPath)
      ? "The project's folder (--path, or the current directory) must be an absolute path on the selected backend: at most 4,096 bytes, without control characters."
    : action === "register" && !boundedText(displayName, 256) ? "--name takes 1 to 256 bytes on one line, without control characters."
    : !Number.isSafeInteger(deadlineMs) || deadlineMs < 1 || deadlineMs > maxDeadlineMs
      ? `--deadline-ms is a whole number from 1 to ${maxDeadlineMs}.`
      : null;
  if (problem) {
    return errorReport(action, "backend_projects_request_invalid", Date.now(), 0,
      { deadlineMs: DEFAULT_PROJECT_COMMAND_DEADLINE_MS, message: problem });
  }
  const profile = backend?.profile;
  if (backend?.error || !profile) {
    return backendErrorReport(action, backend?.error, profile, startedAt, deadlineMs, withRootRefusal);
  }
  let response;
  try {
    response = await requestBackend(
      profile,
      {
        body:
          action === "list"
            ? {
                schemaVersion: PROJECT_CLIENT_SCHEMA_VERSION,
                maxItems: MAX_PROJECT_COMMAND_ITEMS,
              }
            : action === "register"
              ? {
                  schemaVersion: PROJECT_CLIENT_SCHEMA_VERSION,
                  projectId,
                  displayName,
                  root: projectPath,
                }
              : {
                  schemaVersion: PROJECT_CLIENT_SCHEMA_VERSION,
                  projectId,
                },
        operation: `projects.${action}`,
        requiredCapabilities: [`projects.${action}`],
      },
      {
        ...backend.transportOptions,
        deadlineMs,
        maxResponseBytes: MAX_PROJECT_COMMAND_OUTPUT_BYTES,
      },
    );
  } catch (error) {
    return backendErrorReport(action, error, profile, startedAt, deadlineMs, withRootRefusal);
  }
  const parsed = backendPayload(response.result, action, projectId);
  const observedAtMs = Date.now();
  const durationMs = Math.max(0, observedAtMs - startedAt);
  if (parsed.error) {
    return errorReport(action, parsed.error, observedAtMs, durationMs, {
      deadlineMs,
      profileId: profile.id,
    });
  }
  const source = {
    kind: "backend_profile",
    appDaemonRequired: false,
    profileId: profile.id,
    transport: profile.transport.kind,
    backend: backendSourceSummary(response.backend, { verbose }),
  };
  const base = {
    schemaVersion: PROJECT_CLIENT_SCHEMA_VERSION,
    apiVersion: "dure.projects/v1",
    kind: `dure.projects.${action}`,
    complete: true,
    observedAtMs,
    durationMs,
    source,
    limits: {
      deadlineMs,
      maxItems: MAX_PROJECT_COMMAND_ITEMS,
      maxOutputBytes: MAX_PROJECT_COMMAND_OUTPUT_BYTES,
    },
  };
  const report =
    action === "list"
      ? { ...base, projects: parsed.projects }
      : { ...base, project: parsed.projects[0] };
  if (
    Buffer.byteLength(JSON.stringify(report), "utf8") >
    MAX_PROJECT_COMMAND_OUTPUT_BYTES
  ) {
    return errorReport(
      action,
      "backend_projects_output_limit",
      observedAtMs,
      durationMs,
      { deadlineMs, profileId: profile.id },
    );
  }
  return report;
}

export function projectCommandExitCode(report) {
  return report.kind === "dure.projects.error" ? 2 : 0;
}

export function formatProjectCommand(report) {
  if (report.kind === "dure.projects.error") {
    // A project that several fit (project-selector.mjs) is refused with each one,
    // and the command's own input with what it takes.
    if (report.error.code === "backend_projects_request_invalid" && report.error.message) return report.error.message;
    return `Dure projects unavailable: ${report.error.remoteCode ?? report.error.code}` +
      (report.error.message ? `\n${report.error.message}` : "");
  }
  const projects =
    report.kind === "dure.projects.list" ? report.projects : [report.project];
  if (projects.length === 0) return "No Dure projects.";
  // IDs as text shows them (#2924); --project takes the name or this ID.
  const [project, root, repository] = ["id", "rootId", "repositoryId"]
    .map((key) => shortIds(projects.map((item) => item[key])));
  return [
    "PROJECT\tNAME\tROOT ID\tREPOSITORY ID",
    ...projects.map((item) =>
      [project(item.id), item.displayName, root(item.rootId), repository(item.repositoryId)].join("\t"),
    ),
  ].join("\n");
}
