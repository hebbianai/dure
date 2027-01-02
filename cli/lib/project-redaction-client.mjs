// CLI adapter for `dure projects redact` (#5696).
//
// Secret values are never accepted on argv (use --stdin, --env VAR or --file
// PATH) and are never returned by read APIs. Mutations are enforced person-only
// both in the CLI and by the backend (kernel peer / agent-descendant check on
// macOS and Linux) so an agent cannot weaken its project's redaction profile.

import { parseArgs } from "node:util";
import {
  backendCapabilityUnsupported,
  backendCommandErrorReports,
} from "./backend-request-failure.mjs";
import { backendSourceSummary } from "./backend-source.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { DURE_SLUG_RULE, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { boundedText, exactKeys, record } from "./contracts/wire-validation.mjs";
import {
  PROJECT_REDACTION_CAPABILITY,
  readBoundedRegularFile,
  readBoundedStream,
  resolveProjectSelectorStrict,
} from "./redaction-apply.mjs";

const SCHEMA_VERSION = 1;
const DEFAULT_DEADLINE_MS = 2_500;
const MAX_DEADLINE_MS = 10_000;
const MAX_RULES = 128;
const MAX_SECRET_BYTES = 4096;
const MAX_METADATA_RESPONSE_BYTES = 256 * 1024;

const PROJECT_REDACTION_HELP = `dure projects redact — manage a project's redaction profile

Usage:
  dure projects redact show <project> [--backend ID] [--deadline-ms N] [--json] [--verbose]
  dure projects redact add-pattern <project> <name> (--literal TEXT | --wildcard GLOB)
                       [--case-sensitive | --ignore-case] [--replacement TEXT]
                       [--backend ID] [--deadline-ms N] [--json] [--verbose]
  dure projects redact add-secret <project> <name> (--stdin | --env VAR | --file PATH)
                       [--exact] [--replacement TEXT]
                       [--backend ID] [--deadline-ms N] [--json] [--verbose]
  dure projects redact remove <project> <name> [--backend ID] [--deadline-ms N] [--json] [--verbose]
  dure projects redact clear <project> [--backend ID] [--deadline-ms N] [--json] [--verbose]

A project redaction profile layers custom patterns and named secrets on top of
Dure's built-in rules (home folder paths, personal email addresses, registered
Dure logins, private hosts/IPs, and known keys or tokens). Profiles are stored
privately per project on the selected backend and enforced by cloud task checks,
dure redact, and --redact on dure read, dure transcript, and dure runs show.

Patterns
  --literal TEXT      Exact substring match (case-sensitive by default; >= 3 chars).
  --wildcard GLOB     Linear-time token/path glob with * and ? (case-insensitive by
                      default; >= 3 literal chars, no whitespace), e.g. "*.corp.internal",
                      "acct-*", or "/srv/tenants/*".
  --replacement TEXT  Custom placeholder (default: [redacted:<name>]).

Named secrets
  Secret values are never accepted as command-line arguments. Provide them via
  --stdin, --env VAR, or --file PATH (4 to 4096 bytes). One trailing newline is
  stripped unless --exact is set. show never prints stored secret values.

Access
  Only a person running from a terminal outside Dure agent sessions can add,
  remove, or clear rules (enforced by the backend on macOS and Linux).
  Agents can inspect metadata (show) and apply redaction (dure redact / --redact).`;

const { errorReport, backendErrorReport } = backendCommandErrorReports({
  schemaVersion: SCHEMA_VERSION,
  apiVersion: "dure.projects/v1",
  kind: "dure.projects.error",
  defaultDeadlineMs: DEFAULT_DEADLINE_MS,
  limits: {
    maxItems: MAX_RULES * 2,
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
    if (
      token.startsWith("--backend=") ||
      token.startsWith("--deadline-ms=")
    ) {
      leading.push(token);
      continue;
    }
    // Another flag or another subcommand (list, show, accounts, help, etc.).
    return null;
  }
  return null;
}

function parsePattern(value) {
  if (
    !record(value) ||
    !Object.keys(value).every((key) =>
      ["name", "kind", "pattern", "caseSensitive", "replacement"].includes(key),
    ) ||
    !boundedText(value.name, 64) ||
    !["literal", "wildcard"].includes(value.kind) ||
    !boundedText(value.pattern, 256) ||
    typeof value.caseSensitive !== "boolean" ||
    (value.replacement !== undefined && !boundedText(value.replacement, 64))
  ) {
    return null;
  }
  return {
    name: value.name,
    kind: value.kind,
    pattern: value.pattern,
    caseSensitive: value.caseSensitive,
    ...(value.replacement !== undefined ? { replacement: value.replacement } : {}),
  };
}

function parseSecretSummary(value) {
  if (
    !record(value) ||
    !Object.keys(value).every((key) =>
      ["name", "valueLength", "replacement", "updatedAtMs"].includes(key),
    ) ||
    !boundedText(value.name, 64) ||
    !Number.isSafeInteger(value.valueLength) ||
    value.valueLength < 1 ||
    !Number.isSafeInteger(value.updatedAtMs) ||
    value.updatedAtMs < 0 ||
    (value.replacement !== undefined && !boundedText(value.replacement, 64))
  ) {
    return null;
  }
  return {
    name: value.name,
    valueLength: value.valueLength,
    ...(value.replacement !== undefined ? { replacement: value.replacement } : {}),
    updatedAtMs: value.updatedAtMs,
  };
}

function parseProfileSummary(value, projectId) {
  if (value === null) return null;
  if (
    !record(value) ||
    !exactKeys(value, ["schemaVersion", "projectId", "patterns", "secrets", "updatedAtMs"]) ||
    value.schemaVersion !== SCHEMA_VERSION ||
    value.projectId !== projectId ||
    !Array.isArray(value.patterns) ||
    value.patterns.length > MAX_RULES ||
    !Array.isArray(value.secrets) ||
    value.secrets.length > MAX_RULES ||
    !Number.isSafeInteger(value.updatedAtMs) ||
    value.updatedAtMs < 0
  ) {
    return undefined;
  }
  const patterns = value.patterns.map(parsePattern);
  const secrets = value.secrets.map(parseSecretSummary);
  if (patterns.some((item) => item === null) || secrets.some((item) => item === null)) {
    return undefined;
  }
  return {
    schemaVersion: SCHEMA_VERSION,
    projectId: value.projectId,
    patterns,
    secrets,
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
      lines.push(`Project ${report.projectId} has no custom redaction rules.`);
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
      lines.push(`  ${pattern.name}\t${pattern.kind}\t${sensitivity}\t${pattern.pattern}\t-> ${replacement}`);
    }
  }
  if (report.profile.secrets.length > 0) {
    lines.push("", "Named secrets (values hidden):");
    for (const secret of report.profile.secrets) {
      const replacement = secret.replacement ?? `[redacted:${secret.name}]`;
      lines.push(`  ${secret.name}\t${secret.valueLength} bytes\t-> ${replacement}`);
    }
  }
  return lines.join("\n");
}

function stripTrailingLineBreak(value, exact) {
  if (exact) return value;
  if (value.endsWith("\r\n")) return value.slice(0, -2);
  if (value.endsWith("\n")) return value.slice(0, -1);
  return value;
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
  stdin: { type: "boolean" },
  env: { type: "string" },
  file: { type: "string" },
  exact: { type: "boolean" },
};

const VALUE_OPTION_NAMES = new Set([
  "--backend",
  "--deadline-ms",
  "--literal",
  "--wildcard",
  "--replacement",
  "--env",
  "--file",
]);

function requestsHelp(args) {
  if (args.length === 0 || (args.length === 1 && args[0] === "help")) return true;
  for (let i = 0; i < args.length; i += 1) {
    const token = args[i];
    if (token === "--") return false;
    if (VALUE_OPTION_NAMES.has(token)) {
      i += 1; // skip the option's value (e.g. --literal -h)
      continue;
    }
    if (token === "--help" || token === "-h") return true;
  }
  return false;
}

/** Executes `dure projects redact ...` and returns exit code. */
export async function runProjectRedactionCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    environment = process.env,
    stdin = process.stdin,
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
  } catch (error) {
    const literalAt = args.indexOf("--");
    const json = (literalAt === -1 ? args : args.slice(0, literalAt)).includes("--json");
    const report = errorReport("redact", "backend_projects_request_invalid", Date.now(), 0, {
      deadlineMs: DEFAULT_DEADLINE_MS,
      message: `${error.message}\n\n${PROJECT_REDACTION_HELP}`,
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

  if (!["show", "add-pattern", "add-secret", "remove", "clear"].includes(subaction)) {
    return failWith(
      "backend_projects_request_invalid",
      `Unknown redact action ${JSON.stringify(subaction ?? "")}. Expected show, add-pattern, add-secret, remove, or clear.`,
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
  if (subaction !== "show" && callerClaim(environment) !== null) {
    return failWith(
      "project_redaction_person_only",
      "Only a person outside an agent session can change a project's redaction profile.",
    );
  }
  if (
    !rawProject ||
    extra.length > 0 ||
    ((subaction === "show" || subaction === "clear") && ruleName !== undefined) ||
    (["add-pattern", "add-secret", "remove"].includes(subaction) && !ruleName)
  ) {
    return failWith("backend_projects_request_invalid", `Usage:\n${PROJECT_REDACTION_HELP}`);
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
    values.replacement !== undefined ||
    Boolean(values.stdin) ||
    values.env !== undefined ||
    values.file !== undefined ||
    Boolean(values.exact);
  if (subaction === "show") {
    if (hasRuleFlags) {
      return failWith(
        "backend_projects_request_invalid",
        "show takes no pattern or secret options; only --backend, --deadline-ms, --json, and --verbose.",
      );
    }
    operation = "project_redaction.get";
    body = { schemaVersion: SCHEMA_VERSION, projectId };
  } else if (subaction === "clear") {
    if (hasRuleFlags) {
      return failWith(
        "backend_projects_request_invalid",
        "clear takes no pattern or secret options; only --backend, --deadline-ms, --json, and --verbose.",
      );
    }
    body = { schemaVersion: SCHEMA_VERSION, projectId, action: { kind: "clear" } };
  } else if (subaction === "remove") {
    if (hasRuleFlags) {
      return failWith(
        "backend_projects_request_invalid",
        "remove takes no pattern or secret options; only --backend, --deadline-ms, --json, and --verbose.",
      );
    }
    body = { schemaVersion: SCHEMA_VERSION, projectId, action: { kind: "remove", name: ruleName } };
  } else if (subaction === "add-pattern") {
    if (
      (values.literal !== undefined) === (values.wildcard !== undefined) ||
      (values["case-sensitive"] && values["ignore-case"]) ||
      values.stdin ||
      values.env !== undefined ||
      values.file !== undefined ||
      values.exact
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
      action: {
        kind: "add_pattern",
        name: ruleName,
        patternKind,
        pattern: values.literal ?? values.wildcard,
        ...(caseSensitive !== undefined ? { caseSensitive } : {}),
        ...(values.replacement !== undefined ? { replacement: values.replacement } : {}),
      },
    };
  } else {
    const sources = [
      values.stdin ? "stdin" : null,
      values.env !== undefined ? "env" : null,
      values.file !== undefined ? "file" : null,
    ].filter(Boolean);
    if (
      sources.length !== 1 ||
      values.literal !== undefined ||
      values.wildcard !== undefined ||
      values["case-sensitive"] ||
      values["ignore-case"]
    ) {
      return failWith(
        "backend_projects_request_invalid",
        "add-secret requires exactly one secret source: --stdin, --env VAR, or --file PATH (secret values are never accepted as CLI arguments).",
      );
    }
    const exact = Boolean(values.exact);
    // Allow up to 2 extra bytes for a trailing `\r\n` before stripping.
    const readLimit = exact ? MAX_SECRET_BYTES : MAX_SECRET_BYTES + 2;
    let rawValue;
    if (values.env !== undefined) {
      if (!Object.hasOwn(environment, values.env) || environment[values.env] === undefined) {
        return failWith("backend_projects_request_invalid", `Environment variable ${values.env} is not set.`);
      }
      rawValue = String(environment[values.env]);
    } else if (values.file !== undefined) {
      const read = readBoundedRegularFile(values.file, readLimit);
      if (read.error) return failWith("backend_projects_request_invalid", read.error);
      rawValue = stripTrailingLineBreak(read.text, exact);
    } else {
      const read = await readBoundedStream(stdin, readLimit);
      if (read.error) return failWith("backend_projects_request_invalid", read.error);
      rawValue = stripTrailingLineBreak(read.text, exact);
    }
    if (Buffer.byteLength(rawValue, "utf8") > MAX_SECRET_BYTES) {
      return failWith(
        "backend_projects_request_invalid",
        `Named secret value exceeds the ${MAX_SECRET_BYTES}-byte limit.`,
      );
    }
    body = {
      schemaVersion: SCHEMA_VERSION,
      projectId,
      action: {
        kind: "add_secret",
        name: ruleName,
        value: rawValue,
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
