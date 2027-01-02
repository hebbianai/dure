import { backendCommandErrorReports, backendCapabilityUnsupported, CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { backendSourceSummary } from "./backend-source.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { DURE_SLUG_RULE, isDureDomainIdV1, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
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
  if (action === "reader") {
    const { readerId, reader, ended, paths, question, unavailable } = value;
    if (value.projectId !== projectId || typeof ended !== "boolean" ||
      !(readerId === null && reader === null && !ended || isDureDomainIdV1(readerId) && boundedText(reader, 256)) ||
      (unavailable != null && (!readerId || !boundedText(unavailable, 1024))) ||
      (question != null && (!readerId || !record(question) ||
        !Number.isSafeInteger(question.number) || question.number < 1 ||
        !Number.isSafeInteger(question.sinceMs) || question.sinceMs < 0 || question.sinceMs > 8.64e15 ||
        !Number.isSafeInteger(question.waiting) || question.waiting < 0)) ||
      !Array.isArray(paths) || !paths.length || !paths.every(path => boundedText(path, MAX_PROJECT_COMMAND_OUTPUT_BYTES))) {
      return { error: "backend_projects_payload_invalid" };
    }
    return { projectId, readerId, reader, ended, paths, question, unavailable };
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

function withRootRefusal(detail) {
  return { ...detail, ...projectRootRefusal(detail.remoteCode, detail.otherAccount) };
}

function validProjectArguments(action, opts) {
  const [, project, reader] = opts.rest;
  if (action === "register") {
    return opts.rest.length === 2 && !!project && (!opts.pathSpecified || !!opts.path) && (!opts.nameSpecified || !!opts.name);
  }
  if (opts.pathSpecified || opts.nameSpecified) return false;
  if (action === "list") return opts.rest.length === 1;
  if (action === "show" || action === "accounts") return opts.rest.length === 2 && !!project;
  return action === "reader" && !!project && !project.startsWith("-") &&
    (opts.rest.length === 2 || (opts.rest.length === 3 && !!reader && (reader === "--off" || !reader.startsWith("-"))));
}

export async function collectProjectCommand({
  action,
  projectId,
  projectPath,
  reader,
  loadRegistry = () => undefined,
  displayName,
  backend,
  deadlineMs = DEFAULT_PROJECT_COMMAND_DEADLINE_MS,
  maxListDeadlineMs = MAX_PROJECT_COMMAND_DEADLINE_MS,
  requestBackend = performBackendProfileRequest,
  verbose = false,
} = {}) {
  const startedAt = Date.now();
  const maxDeadlineMs = action === "list" ? maxListDeadlineMs : MAX_PROJECT_COMMAND_DEADLINE_MS;
  const profile = backend?.profile;
  const refusal = message => errorReport(action, "backend_projects_request_invalid", Date.now(), 0,
    { deadlineMs, profileId: profile?.id, message });
  const update = "This Dure backend can't set a project reader yet. Update it.";
  if (action === "reader" && profile && !backend.error) {
    if (backendCapabilityUnsupported(backend, "projects.reader", "set a project reader")) return refusal(update);
    const { wholeProjectId } = await import("./project-selector.mjs");
    const selected = await wholeProjectId(projectId, { backend, requestBackend });
    if (selected.error) return refusal(selected.error.message);
    projectId = selected.projectId;
  }
  // What is wrong with the command's own input, so that the next try is right.
  // A name that selected no project reaches `show` as typed.
  const problem = !["list", "register", "show", "reader"].includes(action) ? "Unknown project command."
    : action === "register" && !isDureSlugV1(projectId) ? `A project ID is ${DURE_SLUG_RULE}.`
    : ["show", "reader"].includes(action) && !isDureSlugV1(projectId)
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
  if (backend?.error || !profile) {
    return backendErrorReport(action, backend?.error, profile, startedAt, deadlineMs, withRootRefusal);
  }
  let response;
  try {
    const setting = {};
    if (action === "reader") {
      if (reader === "--off") setting.off = true;
      else if (reader !== undefined) {
        const { resolveRunAgent } = await import("./run-agent-selection.mjs");
        const selected = await resolveRunAgent({ selector: reader, registry: loadRegistry(), backend, requestBackend,
          strict: true, retry: id => ["projects", "reader", projectId, id, "--backend", profile.id] });
        if (selected.error) return refusal(selected.error.message);
        setting.readerId = (selected.run ?? selected.agent).agentId;
        if (profile.transport.kind === "local" && !profile.default) setting.backend = profile.id;
      }
    }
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
                  ...setting,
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
    if (action === "reader" && CAPABILITY_MISSING.has(error?.code)) return refusal(update);
    return backendErrorReport(action, error, profile, startedAt, deadlineMs, withRootRefusal);
  }
  if (action === "reader" && response?.result?.schemaVersion === 1 && response.result.state === "refused" &&
      boundedText(response.result.message, 1024)) return refusal(response.result.message);
  const parsed = backendPayload(response?.result, action, projectId);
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
      : action === "reader" ? { ...base, ...parsed } : { ...base, project: parsed.projects[0] };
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
  if (report.kind === "dure.projects.reader") {
    const name = report.ended ? `${report.reader} has ended. Choose another reader.` : report.reader ?? "Off";
    const lines = [];
    if (report.unavailable) lines.push(report.unavailable);
    if (report.question && !report.ended) {
      const { number, sinceMs, waiting } = report.question;
      const time = new Date(sinceMs).toTimeString().slice(0, 5);
      const more = waiting === 0 ? "" : waiting === 1 ? " 1 more waits." : ` ${waiting} more wait.`;
      lines.push(`${name} has PR #${number} since ${time}.${more}`);
    }
    if (!lines.length) lines.push(name);
    return [...lines, ...report.paths].join("\n");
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

export async function runProjectsCliCommand(
  opts,
  { groupSubcommand, commandUsage, PROJECTS_COMMANDS, resolveBackend, wholeProjectId, loadClientProjection, projectPathSelector, fail, stdout = process.stdout },
) {
  const action = groupSubcommand(PROJECTS_COMMANDS, opts.rest, ["list", "show", "register", "reader", "accounts"], opts.literalStart);
  if (action === undefined) return 0;
  const projectId = opts.rest[1];
  const registering = action === "register";
  if (!validProjectArguments(action, opts)) fail(`Usage: ${commandUsage(PROJECTS_COMMANDS, action)}`);
  const backend = await resolveBackend(opts);
  if (action === "accounts") {
    const { runProjectAccountsCommand } = await import("./project-accounts-client.mjs");
    await runProjectAccountsCommand({ projectId, backend, opts, wholeProjectId, projectErrorReport: errorReport });
    return process.exitCode ?? 0;
  }
  const shown = action === "show" ? await wholeProjectId(projectId, { backend }) : { projectId };
  const report = shown.error ? errorReport(action, shown.error.code, Date.now(), 0, shown.error) : await collectProjectCommand({
    action,
    projectId: shown.projectId,
    reader: opts.rest[2],
    loadRegistry: loadClientProjection,
    projectPath: registering ? projectPathSelector(opts, backend, true) : undefined,
    displayName: registering ? opts.name || projectId : undefined,
    backend,
    deadlineMs: opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
    verbose: opts.verbose === true,
  });
  stdout.write(`${opts.json ? JSON.stringify(report) : formatProjectCommand(report)}\n`);
  return projectCommandExitCode(report);
}
