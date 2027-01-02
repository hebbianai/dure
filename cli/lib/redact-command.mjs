// `dure redact` (#5696): redact text, piped output, or a file on this computer
// using Dure's built-in private-detail & secret rules plus a local project's
// redaction profile. Text is never sent to another computer to be redacted.

import { parseArgs } from "node:util";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import {
  applyRedaction,
  LOCAL_REDACTION_ONLY_MESSAGE,
  MAX_CLI_REDACT_INPUT_BYTES,
  readBoundedRegularFile,
  readBoundedStream,
  resolveOptionalProjectId,
} from "./redaction-apply.mjs";

const DEFAULT_DEADLINE_MS = 10_000;
const MAX_DEADLINE_MS = 10_000;

const REDACT_HELP = `dure redact — redact private details and project patterns from text or files

Usage:
  dure redact [--project ID | --path PATH | --no-project] [--file PATH | --stdin]
              [--deadline-ms N] [--json] [--verbose] [--] [text...]
  some-command | dure redact [--project ID]

Applies Dure's built-in rules (home folder paths, personal email addresses,
registered Dure logins, private hosts/IPs, and known keys or tokens) together
with the project's redaction profile (configured via \`dure projects redact\`).
Always runs on this computer's local backend; text is never sent to another
computer to be redacted.

Project selection
  --project ID    Use that project's redaction profile (ID, name, or prefix).
  --path PATH     Resolve the registered project containing PATH.
  --no-project    Apply built-in rules only, ignoring the current directory's project.
  (default)       If the current directory is inside a registered project on this
                  computer, apply its profile automatically; otherwise warn on
                  stderr and apply built-in rules only.

Input source (choose one; piped stdin is read automatically when no text is given)
  --file PATH     Read a regular UTF-8 file (up to 2 MiB).
  --stdin         Read UTF-8 text from standard input (up to 2 MiB).
  text...         Join positional words with spaces; put -- before a leading dash.

Output
  Default prints redacted text to stdout. --json wraps the redacted text with
  replacement counts and matched project rule names (dure.redact/v1).`;

const REDACT_OPTIONS = {
  project: { type: "string", short: "p" },
  path: { type: "string" },
  "no-project": { type: "boolean" },
  file: { type: "string" },
  stdin: { type: "boolean" },
  backend: { type: "string" },
  "deadline-ms": { type: "string" },
  json: { type: "boolean" },
  verbose: { type: "boolean" },
  help: { type: "boolean", short: "h" },
};

function errorEnvelope(code, message) {
  return {
    schemaVersion: 1,
    apiVersion: "dure.redact/v1",
    kind: "dure.redact.error",
    ok: false,
    error: { code, message },
  };
}

export async function runRedactCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    cwd = process.cwd(),
    stdin = process.stdin,
    stdout = process.stdout,
    stderr = process.stderr,
  },
) {
  if ((args.length === 1 && args[0] === "help") || args.includes("--help") || args.includes("-h")) {
    const literalAt = args.indexOf("--");
    const optionSlice = literalAt === -1 ? args : args.slice(0, literalAt);
    if ((args.length === 1 && args[0] === "help") || optionSlice.includes("--help") || optionSlice.includes("-h")) {
      stdout.write(`${REDACT_HELP}\n`);
      return 0;
    }
  }

  const wantsJson = (() => {
    const literalAt = args.indexOf("--");
    const optionSlice = literalAt === -1 ? args : args.slice(0, literalAt);
    return optionSlice.includes("--json");
  })();

  const failWith = (code, message) => {
    if (wantsJson) stdout.write(`${JSON.stringify(errorEnvelope(code, message))}\n`);
    else stderr.write(`${code}: ${message}\n`);
    return 2;
  };

  let parsed;
  try {
    parsed = parseArgs({
      args,
      options: REDACT_OPTIONS,
      allowPositionals: true,
      strict: true,
    });
  } catch {
    // Never echo parseArgs' error.message: it quotes unknown options, which
    // would echo raw input beginning with '-' (for example `-----BEGIN ...`).
    return failWith(
      "backend_projects_request_invalid",
      wantsJson
        ? "Could not parse command options. Put -- before text that starts with '-'."
        : `Could not parse command options. Put -- before text that starts with '-'.\n\n${REDACT_HELP}`,
    );
  }

  const { values, positionals } = parsed;
  const json = Boolean(values.json);
  const verbose = Boolean(values.verbose);
  const deadlineMs =
    values["deadline-ms"] === undefined ? DEFAULT_DEADLINE_MS : Number(values["deadline-ms"]);
  if (!Number.isSafeInteger(deadlineMs) || deadlineMs < 1 || deadlineMs > MAX_DEADLINE_MS) {
    return failWith(
      "backend_projects_request_invalid",
      `--deadline-ms is a whole number from 1 to ${MAX_DEADLINE_MS}.`,
    );
  }

  const projectFlags = [
    values.project !== undefined ? "--project" : null,
    values.path !== undefined ? "--path" : null,
    values["no-project"] ? "--no-project" : null,
  ].filter(Boolean);
  if (projectFlags.length > 1) {
    return failWith(
      "backend_projects_request_invalid",
      `Use at most one of --project, --path, or --no-project (got ${projectFlags.join(" and ")}).`,
    );
  }

  const inputSources = [
    values.file !== undefined ? "--file" : null,
    values.stdin ? "--stdin" : null,
    positionals.length > 0 ? "text" : null,
  ].filter(Boolean);
  if (inputSources.length > 1) {
    return failWith(
      "backend_projects_request_invalid",
      "Choose one input source: --file PATH, --stdin, or positional text.",
    );
  }

  // Always resolve this computer's local backend unless `--backend` was
  // explicitly given; refuse any non-local backend before reading or sending text.
  const backend = await resolveBackend(
    values.backend !== undefined
      ? { backendSpecified: true, backend: values.backend }
      : { backendSpecified: true, backend: "local" },
  );
  if (backend?.error || !backend?.profile) {
    return failWith(
      backend?.error?.code ?? "backend_projects_request_invalid",
      backend?.error?.message ?? "No local backend profile is available.",
    );
  }
  if (backend.profile.transport?.kind !== "local") {
    return failWith("backend_projects_request_invalid", LOCAL_REDACTION_ONLY_MESSAGE);
  }

  let text;
  if (values.file !== undefined) {
    const read = readBoundedRegularFile(values.file, MAX_CLI_REDACT_INPUT_BYTES);
    if (read.error) return failWith("backend_projects_request_invalid", read.error);
    text = read.text;
  } else if (values.stdin || (inputSources.length === 0 && stdin.isTTY !== true)) {
    const read = await readBoundedStream(stdin, MAX_CLI_REDACT_INPUT_BYTES);
    if (read.error) return failWith("backend_projects_output_limit", read.error);
    text = read.text;
  } else if (positionals.length > 0) {
    text = positionals.join(" ");
  } else {
    return failWith(
      "backend_projects_request_invalid",
      `Provide text, --file PATH, or pipe input on stdin.\n\n${REDACT_HELP}`,
    );
  }

  const resolvedProject = await resolveOptionalProjectId({
    project: values.project,
    path: values.path,
    noProject: Boolean(values["no-project"]),
    cwd,
    backend,
    deadlineMs,
    requestBackend,
  });
  if (resolvedProject.error) {
    return failWith(resolvedProject.error.code, resolvedProject.error.message);
  }
  if (resolvedProject.inferredFromCwd && resolvedProject.projectId) {
    const label =
      resolvedProject.projectDisplayName &&
      resolvedProject.projectDisplayName !== resolvedProject.projectId
        ? `${resolvedProject.projectDisplayName} (${resolvedProject.projectId})`
        : resolvedProject.projectId;
    stderr.write(
      `Note: using project redaction profile for ${label}. Pass --no-project for built-in rules only.\n`,
    );
  }
  if (resolvedProject.unregisteredCwd) {
    stderr.write(
      "Note: no registered project matches this directory; applying built-in redaction rules only. Pass --project <id> or --no-project to silence this note.\n",
    );
  }

  const applied = await applyRedaction({
    text,
    projectId: resolvedProject.projectId,
    backend,
    deadlineMs,
    requestBackend,
    verbose,
  });
  if (!applied.ok) {
    return failWith(
      applied.error.remoteCode ?? applied.error.code ?? "backend_projects_request_invalid",
      applied.error.message ?? "Redaction failed.",
    );
  }

  if (json) {
    stdout.write(
      `${JSON.stringify({
        schemaVersion: 1,
        apiVersion: "dure.redact/v1",
        kind: "dure.redact",
        ok: true,
        ...(applied.projectId !== undefined ? { projectId: applied.projectId } : {}),
        builtinsOnly: applied.projectId === undefined,
        ...(resolvedProject.unregisteredCwd
          ? { note: "No registered project matches this directory; applied built-in redaction rules only." }
          : {}),
        text: applied.text,
        redactedCount: applied.redactedCount,
        counts: applied.counts,
        rules: applied.rules,
        source: applied.source,
      })}\n`,
    );
  } else {
    stdout.write(applied.text);
  }
  return 0;
}
