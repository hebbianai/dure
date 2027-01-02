// CLI adapter for `dure projects redact` (#5696).
//
// Patterns are stored readable per project and are never for passwords or
// secrets (built-in rules handle known keys and tokens). Agents may add a
// pattern under a new name; replacing, removing, or clearing requires a person.

import { parseArgs } from "node:util";
import {
  backendCapabilityUnsupported,
  backendCommandErrorReports,
} from "./backend-request-failure.mjs";
import { backendSourceSummary } from "./backend-source.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { commandGroupHelp } from "./command-help.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { DURE_SLUG_RULE, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { boundedText, exactKeys, record } from "./contracts/wire-validation.mjs";
import { PROJECTS_COMMANDS } from "./projects-commands-help.mjs";
import {
  PROJECT_REDACTION_CAPABILITY,
  resolveProjectSelectorStrict,
} from "./redaction-apply.mjs";

const SCHEMA_VERSION = 1;
const DEFAULT_DEADLINE_MS = 2_500;
const MAX_DEADLINE_MS = 10_000;
const MAX_RULES = 128;
const MAX_METADATA_RESPONSE_BYTES = 256 * 1024;

const PROJECT_REDACTION_HELP = commandGroupHelp(PROJECTS_COMMANDS, ["redact", "--help"]);

const { errorReport, backendErrorReport } = backendCommandErrorReports({
  schemaVersion: SCHEMA_VERSION,
  apiVersion: "dure.projects/v1",
  kind: "dure.projects.error",
  defaultDeadlineMs: DEFAULT_DEADLINE_MS,
  limits: {
    maxItems: MAX_RULES,
    maxOutputBytes: MAX_METADATA_RESPONSE_BYTES,
  },
});

const LEADING_VALUE_OPTIONS = new Set(["--backend", "--deadline-ms"]);
const LEADING_BOOL_OPTIONS = new Set(["--json", "--verbose", "-v"]);

/** If `rest` (args after `dure projects`) selects the `redact` subcommand —
 * including when leading flags like `--backend prod` precede `redact` — returns
 * the normalized argument array for `runProjectRedactionCommand`; otherwise
 * returns `null`. */
export function extractProjectsRedactArgs(rest) {
  const leading = [];
  for (let i = 0; i < rest.length; i += 1) {
    const token = rest[i];
    if (token === "--") return null;
    if (token === "redact") {
      return [...leading, ...rest.slice(i + 1)];
    }
    if (LEADING_BOOL_OPTIONS.has(token)) {
      leading.push(token);
      continue;
    }
    if (LEADING_VALUE_OPTIONS.has(token)) {
      if (i + 1 >= rest.length) return null;
      leading.push(token, rest[i + 1]);
      i += 1;
      continue;
    }
    if (token.startsWith("--backend=") || token.startsWith("--deadline-ms=")) {
      leading.push(token);
      continue;
    }
    return null;
  }
  return null;
}

function parsePattern(value) {
  if (
    !record(value) ||
    !Object.keys(value).every((key) =>
      ["name", "kind", "pattern", "caseSensitive", "replacement", "addedBy"].includes(key),
    ) ||
    !boundedText(value.name, 64) ||
    !["literal", "wildcard"].includes(value.kind) ||
    !boundedText(value.pattern, 256) ||
    typeof value.caseSensitive !== "boolean" ||
    (value.replacement !== undefined && !boundedText(value.replacement, 64)) ||
    (value.addedBy !== undefined && !["person", "agent"].includes(value.addedBy))
  ) {
    return null;
  }
  return {
    name: value.name,
    kind: value.kind,
    pattern: value.pattern,
    caseSensitive: value.caseSensitive,
    ...(value.replacement !== undefined ? { replacement: value.replacement } : {}),
    ...(value.addedBy !== undefined ? { addedBy: value.addedBy } : {}),
  };
}

function parseProfileSummary(value, projectId) {
  if (value === null) return null;
  if (
    !record(value) ||
    !exactKeys(value, ["schemaVersion", "projectId", "patterns", "updatedAtMs"]) ||
    value.schemaVersion !== SCHEMA_VERSION ||
    value.projectId !== projectId ||
    !Array.isArray(value.patterns) ||
    value.patterns.length > MAX_RULES ||
    !Number.isSafeInteger(value.updatedAtMs) ||
    value.updatedAtMs < 0
  ) {
    return undefined;
  }
  const patterns = value.patterns.map(parsePattern);
  if (patterns.some((item) => item === null)) return undefined;
  return {
    schemaVersion: SCHEMA_VERSION,
    projectId: value.projectId,
    patterns,
    updatedAtMs: value.updatedAtMs,
  };
}

function parseProfileResponse(value, projectId) {
  if (
    !record(value) ||
    value.schemaVersion !== SCHEMA_VERSION ||
    value.projectId !== projectId ||
    typeof value.configured !== "boolean" ||
    !Array.isArray(value.builtins) ||
    !value.builtins.every((item) => typeof item === "string")
  ) {
    return { error: "backend_projects_payload_invalid" };
  }
  const profile = parseProfileSummary(value.profile, projectId);
  if (profile === undefined) return { error: "backend_projects_payload_invalid" };
  return {
    configured: value.configured,
    profile,
    builtins: value.builtins,
    ...(typeof value.removed === "boolean" ? { removed: value.removed } : {}),
    ...(typeof value.cleared === "boolean" ? { cleared: value.cleared } : {}),
  };
}

async function requestProfileOperation({
  subaction,
  operation,
  projectId,
  body,
  backend,
  deadlineMs,
  requestBackend,
  verbose,
}) {
  const startedAt = Date.now();
  if (!isDureSlugV1(projectId)) {
    return errorReport("redact", "backend_projects_request_invalid", Date.now(), 0, {
      deadlineMs,
      message: `${JSON.stringify(projectId ?? "")} is not a project ID (${DURE_SLUG_RULE}), and no project of that name was found. dure projects list shows the projects there are.`,
    });
  }
  const profile = backend?.profile;
  if (backend?.error || !profile) {
    return backendErrorReport("redact", backend?.error, profile, startedAt, deadlineMs);
  }
  let response;
  try {
    response = await requestBackend(
      profile,
      {
        operation,
        requiredCapabilities: [PROJECT_REDACTION_CAPABILITY],
        body,
      },
      {
        ...backend.transportOptions,
        deadlineMs,
        maxResponseBytes: MAX_METADATA_RESPONSE_BYTES,
      },
    );
  } catch (error) {
    return backendErrorReport("redact", error, profile, startedAt, deadlineMs);
  }
  const parsed = parseProfileResponse(response?.result, projectId);
  const observedAtMs = Date.now();
  const durationMs = Math.max(0, observedAtMs - startedAt);
  if (parsed.error) {
    return errorReport("redact", parsed.error, observedAtMs, durationMs, {
      deadlineMs,
      profileId: profile.id,
    });
  }
  return {
    schemaVersion: SCHEMA_VERSION,
    apiVersion: "dure.projects/v1",
    kind: "dure.projects.redaction",
    subaction,
    complete: true,
    observedAtMs,
    durationMs,
    source: {
      kind: "backend_profile",
      appDaemonRequired: false,
      profileId: profile.id,
      transportKind: profile.transport.kind,
      backend: backendSourceSummary(response.backend, { verbose }),
    },
    projectId,
    ...parsed,
  };
}

function formatProjectRedaction(report) {
  if (report.kind === "dure.projects.error") {
    return `${report.error.remoteCode ?? report.error.code}: ${report.error.message}`;
  }
  const lines = [];
  if (report.subaction === "clear") {
    lines.push(
      report.cleared
        ? `Cleared the redaction profile for project ${report.projectId}.`
        : `Project ${report.projectId} had no custom redaction profile.`,
    );
  } else if (report.subaction === "remove") {
    lines.push(
      report.removed
        ? `Removed the rule from project ${report.projectId}.`
        : `No rule with that name was found in project ${report.projectId}.`,
    );
  }
  if (!report.configured || !report.profile) {
    if (lines.length === 0) {
      lines.push(`Project ${report.projectId} has no custom redaction patterns.`);
    }
    lines.push("Built-in redaction is always active: home paths, personal emails, registered logins, private hosts/IPs, and known secrets.");
    return lines.join("\n");
  }
  if (lines.length === 0) {
    lines.push(`Redaction profile for project ${report.projectId}:`);
  }
  lines.push("Built-in: home paths, personal emails, registered logins, private hosts/IPs, known secrets");
  if (report.profile.patterns.length > 0) {
    lines.push("", "Patterns:");
    for (const pattern of report.profile.patterns) {
      const sensitivity = pattern.caseSensitive ? "case-sensitive" : "ignore-case";
      const replacement = pattern.replacement ?? `[redacted:${pattern.name}]`;
      const author = pattern.addedBy ?? "unknown";
      lines.push(
        `  ${pattern.name}\t${pattern.kind}\t${sensitivity}\tadded by ${author}\t${pattern.pattern}\t-> ${replacement}`,
      );
    }
  }
  return lines.join("\n");
}

const REDACT_SUB_OPTIONS = {
  backend: { type: "string" },
  "deadline-ms": { type: "string" },
  json: { type: "boolean" },
  verbose: { type: "boolean", short: "v" },
  help: { type: "boolean", short: "h" },
  literal: { type: "string" },
  wildcard: { type: "string" },
  "case-sensitive": { type: "boolean" },
  "ignore-case": { type: "boolean" },
  replacement: { type: "string" },
};

const VALUE_OPTION_NAMES = new Set([
  "--backend",
  "--deadline-ms",
  "--literal",
  "--wildcard",
  "--replacement",
]);

function requestsHelp(args) {
  if (args.length === 0 || (args.length === 1 && args[0] === "help")) return true;
  for (let i = 0; i < args.length; i += 1) {
    const token = args[i];
    if (token === "--") return false;
    if (VALUE_OPTION_NAMES.has(token)) {
      i += 1;
      continue;
    }
    if (token === "--help" || token === "-h") return true;
  }
  return false;
}

/** Identifies whether the calling shell belongs to an agent (as opposed to an
 * external terminal or a plain non-agent Dure terminal pane). */
async function detectAgentCaller({ environment, loadRegistry, identifyCaller }) {
  const claim = callerClaim(environment);
  if (!claim) return { isAgent: false, claim: null };
  if (claim.agentId) return { isAgent: true, claim };
  const observed = await identifyCaller({ loadRegistry, environment });
  const isAgent =
    observed.source === "caller_agent" ||
    (Array.isArray(observed.agents) && observed.agents.length > 0) ||
    Boolean(observed.unread);
  return { isAgent, claim: isAgent ? claim : null };
}

/** Executes `dure projects redact ...` and returns exit code. */
export async function runProjectRedactionCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    loadRegistry = () => ({ state: "absent", agents: [] }),
    identifyCaller = callerAgent,
    environment = process.env,
    stdout = process.stdout,
    stderr = process.stderr,
  },
) {
  if (requestsHelp(args)) {
    stdout.write(`${PROJECT_REDACTION_HELP}\n`);
    return 0;
  }

  let parsed;
  try {
    parsed = parseArgs({
      args,
      options: REDACT_SUB_OPTIONS,
      allowPositionals: true,
      strict: true,
    });
  } catch {
    // Never echo parseArgs' error.message: it quotes unknown options, which
    // could echo sensitive values starting with '-'.
    const literalAt = args.indexOf("--");
    const json = (literalAt === -1 ? args : args.slice(0, literalAt)).includes("--json");
    const report = errorReport("redact", "backend_projects_request_invalid", Date.now(), 0, {
      deadlineMs: DEFAULT_DEADLINE_MS,
      message: json
        ? "Could not parse command options. Use --literal=TEXT or --wildcard=GLOB for values starting with '-'."
        : `Could not parse command options. Use --literal=TEXT or --wildcard=GLOB for values starting with '-'.\n\n${PROJECT_REDACTION_HELP}`,
    });
    if (json) stdout.write(`${JSON.stringify(report)}\n`);
    else stderr.write(`${report.error.message}\n`);
    return 2;
  }

  const { values, positionals } = parsed;
  const [subaction, rawProject, ruleName, ...extra] = positionals;
  const json = Boolean(values.json);
  const verbose = Boolean(values.verbose);
  const emitReport = (report) => {
    if (json) stdout.write(`${JSON.stringify(report)}\n`);
    else if (report.kind === "dure.projects.error") stderr.write(`${formatProjectRedaction(report)}\n`);
    else stdout.write(`${formatProjectRedaction(report)}\n`);
  };
  const failWith = (code, message) => {
    emitReport(
      errorReport("redact", code, Date.now(), 0, {
        deadlineMs: DEFAULT_DEADLINE_MS,
        message,
      }),
    );
    return 2;
  };

  if (!["show", "add-pattern", "remove", "clear"].includes(subaction)) {
    return failWith(
      "backend_projects_request_invalid",
      `Unknown redact action. Expected show, add-pattern, remove, or clear.\n\n${PROJECT_REDACTION_HELP}`,
    );
  }
  const deadlineMs =
    values["deadline-ms"] === undefined ? DEFAULT_DEADLINE_MS : Number(values["deadline-ms"]);
  if (!Number.isSafeInteger(deadlineMs) || deadlineMs < 1 || deadlineMs > MAX_DEADLINE_MS) {
    return failWith(
      "backend_projects_request_invalid",
      `--deadline-ms is a whole number from 1 to ${MAX_DEADLINE_MS}.`,
    );
  }
  if (
    !rawProject ||
    extra.length > 0 ||
    ((subaction === "show" || subaction === "clear") && ruleName !== undefined) ||
    (["add-pattern", "remove"].includes(subaction) && !ruleName)
  ) {
    return failWith("backend_projects_request_invalid", PROJECT_REDACTION_HELP);
  }

  const callerInfo = subaction === "show"
    ? { isAgent: false, claim: null }
    : await detectAgentCaller({ environment, loadRegistry, identifyCaller });
  if ((subaction === "remove" || subaction === "clear") && callerInfo.isAgent) {
    return failWith(
      "project_redaction_person_only",
      `Only a person can ${subaction === "clear" ? "clear a project's redaction profile" : "remove a rule from a project's redaction profile"}.`,
    );
  }
  if (subaction === "add-pattern" && values.replacement !== undefined && callerInfo.isAgent) {
    return failWith(
      "project_redaction_person_only",
      "Only a person can set a custom replacement for a redaction rule.",
    );
  }

  const backend = await resolveBackend({
    backendSpecified: values.backend !== undefined,
    backend: values.backend,
  });
  if (backend?.error || !backend?.profile) {
    emitReport(backendErrorReport("redact", backend?.error, backend?.profile, Date.now(), deadlineMs));
    return 2;
  }

  const unsupported = backendCapabilityUnsupported(
    backend,
    PROJECT_REDACTION_CAPABILITY,
    "manage a project redaction profile",
  );
  if (unsupported) {
    return failWith(unsupported.code, unsupported.message);
  }

  const selected = await resolveProjectSelectorStrict(rawProject, { backend, requestBackend });
  if (selected.error) {
    return failWith(selected.error.code ?? "backend_projects_request_invalid", selected.error.message);
  }
  const projectId = selected.projectId;

  let operation = "project_redaction.update";
  let body;
  const hasRuleFlags =
    values.literal !== undefined ||
    values.wildcard !== undefined ||
    Boolean(values["case-sensitive"]) ||
    Boolean(values["ignore-case"]) ||
    values.replacement !== undefined;
  const callerField = callerInfo.claim ? { caller: callerInfo.claim } : {};

  if (subaction === "show") {
    if (hasRuleFlags) {
      return failWith(
        "backend_projects_request_invalid",
        "show takes no pattern options; only --backend, --deadline-ms, --json, and --verbose.",
      );
    }
    operation = "project_redaction.get";
    body = { schemaVersion: SCHEMA_VERSION, projectId };
  } else if (subaction === "clear") {
    if (hasRuleFlags) {
      return failWith(
        "backend_projects_request_invalid",
        "clear takes no pattern options; only --backend, --deadline-ms, --json, and --verbose.",
      );
    }
    body = { schemaVersion: SCHEMA_VERSION, projectId, ...callerField, action: { kind: "clear" } };
  } else if (subaction === "remove") {
    if (hasRuleFlags) {
      return failWith(
        "backend_projects_request_invalid",
        "remove takes no pattern options; only --backend, --deadline-ms, --json, and --verbose.",
      );
    }
    body = {
      schemaVersion: SCHEMA_VERSION,
      projectId,
      ...callerField,
      action: { kind: "remove", name: ruleName },
    };
  } else {
    if (
      (values.literal !== undefined) === (values.wildcard !== undefined) ||
      (values["case-sensitive"] && values["ignore-case"])
    ) {
      return failWith(
        "backend_projects_request_invalid",
        "add-pattern requires exactly one of --literal TEXT or --wildcard GLOB, with optional --case-sensitive / --ignore-case and --replacement TEXT.",
      );
    }
    const patternKind = values.literal !== undefined ? "literal" : "wildcard";
    const caseSensitive = values["case-sensitive"]
      ? true
      : values["ignore-case"]
        ? false
        : undefined;
    body = {
      schemaVersion: SCHEMA_VERSION,
      projectId,
      ...callerField,
      action: {
        kind: "add_pattern",
        name: ruleName,
        patternKind,
        pattern: values.literal ?? values.wildcard,
        ...(caseSensitive !== undefined ? { caseSensitive } : {}),
        ...(values.replacement !== undefined ? { replacement: values.replacement } : {}),
      },
    };
  }

  const report = await requestProfileOperation({
    subaction,
    operation,
    projectId,
    body,
    backend,
    deadlineMs,
    requestBackend,
    verbose,
  });
  emitReport(report);
  return report.kind === "dure.projects.error" ? 2 : 0;
}
