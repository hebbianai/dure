// `dure redact` (#5696): redact text, piped output, or a file using Dure's
// built-in private-detail & secret rules plus the active project's redaction
// profile.

import { parseArgs } from "node:util";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import {
  applyRedaction,
  MAX_CLI_REDACT_INPUT_BYTES,
  readBoundedRegularFile,
  readBoundedStream,
  resolveOptionalProjectId,
} from "./redaction-apply.mjs";

const DEFAULT_DEADLINE_MS = 10_000;
const MAX_DEADLINE_MS = 10_000;

const REDACT_HELP = `dure redact — redact private details and project secrets from text or files

Usage:
  dure redact [--project ID | --path PATH | --no-project] [--file PATH | --stdin]
              [--backend ID] [--deadline-ms N] [--json] [--verbose] [--] [text...]
  some-command | dure redact [--project ID]

Applies Dure's built-in rules (home folder paths, personal email addresses,
registered Dure logins, private hosts/IPs, and known keys or tokens) together
with the project's redaction profile (configured via \`dure projects redact\`).

Project selection
  --project ID    Use that project's redaction profile (ID, name, or prefix).
  --path PATH     Resolve the registered project containing PATH.
  --no-project    Apply built-in rules only, ignoring the current directory's project.
  (default)       If the current directory is inside a registered project on the
                  selected backend, apply that project's profile automatically.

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
    // Only treat -h/--help before `--` as help.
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
  } catch (error) {
    return failWith("redact_request_invalid", `${error.message}\n\n${REDACT_HELP}`);
  }

  const { values, positionals } = parsed;
  const json = Boolean(values.json);
  const verbose = Boolean(values.verbose);
  const deadlineMs =
    values["deadline-ms"] === undefined ? DEFAULT_DEADLINE_MS : Number(values["deadline-ms"]);
  if (!Number.isSafeInteger(deadlineMs) || deadlineMs < 1 || deadlineMs > MAX_DEADLINE_MS) {
    return failWith(
      "redact_request_invalid",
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
      "redact_request_invalid",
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
      "redact_request_invalid",
      "Choose one input source: --file PATH, --stdin, or positional text.",
    );
  }

  let text;
  if (values.file !== undefined) {
    const read = readBoundedRegularFile(values.file, MAX_CLI_REDACT_INPUT_BYTES);
    if (read.error) return failWith("redact_input_unreadable", read.error);
    text = read.text;
  } else if (values.stdin || (inputSources.length === 0 && stdin.isTTY !== true)) {
    const read = await readBoundedStream(stdin, MAX_CLI_REDACT_INPUT_BYTES);
    if (read.error) return failWith("redact_input_too_large", read.error);
    text = read.text;
  } else if (positionals.length > 0) {
    text = positionals.join(" ");
  } else {
    return failWith(
      "redact_request_invalid",
      "Provide text, --file PATH, or pipe input on stdin.\n\n" + REDACT_HELP,
    );
  }

  const backend = await resolveBackend({
    backendSpecified: values.backend !== undefined,
    backend: values.backend,
  });
  if (backend?.error || !backend?.profile) {
    return failWith(
      backend?.error?.code ?? "backend_unavailable",
      backend?.error?.message ?? "No backend profile is available.",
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
      applied.error.remoteCode ?? applied.error.code ?? "redact_failed",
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
