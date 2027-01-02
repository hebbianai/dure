// Shared CLI redaction application, KeyBlock-safe chunking with raw-text
// border checks, bounded strict-UTF-8 file/stdin readers, and fail-closed
// local-only project resolution for `dure redact` and `--redact` (#5696).

import { closeSync, constants, fstatSync, openSync, readSync } from "node:fs";
import { resolve as resolvePath } from "node:path";
import {
  backendCapabilityUnsupported,
  backendCommandErrorReports,
} from "./backend-request-failure.mjs";
import { backendSourceSummary } from "./backend-source.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { DURE_SLUG_RULE, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { listProjects, selectProject } from "./project-selector.mjs";

export const PROJECT_REDACTION_CAPABILITY = "project_redaction.v1";

const SCHEMA_VERSION = 1;
const DEFAULT_DEADLINE_MS = 2_500;
const APPLY_DEADLINE_MS = 10_000;
/** Maximum total bytes `dure redact` accepts (split into backend-safe chunks). */
export const MAX_CLI_REDACT_INPUT_BYTES = 2 * 1024 * 1024;
/** Maximum JSON-encoded text chunk bytes per backend `project_redaction.apply`
 * call. Bounded to 48 KiB so even worst-case literal expansion stays well
 * within the 2 MiB backend response frame. */
const MAX_CHUNK_JSON_BYTES = 48 * 1024;
const MAX_APPLY_RESPONSE_BYTES = 2 * 1024 * 1024;
/** Matches `dure_team::redact::MAX_LABEL`. */
const MAX_KEY_BLOCK_LABEL_BYTES = 64;
const KEY_BLOCK_PREFIX = "-----BEGIN ";
const REDACTED_MARKER = "[redacted]";
const LINE_TOO_LONG_MESSAGE =
  "A single line exceeds the 48 KiB per-request redaction limit; split long lines before redacting.";

const UTF8_STRICT = new TextDecoder("utf-8", { fatal: true });

export const LOCAL_REDACTION_ONLY_MESSAGE =
  "Text is never sent to another computer to be redacted. Run redaction on this computer (or run --redact on that server directly so output is redacted there first).";

const { backendErrorReport } = backendCommandErrorReports({
  schemaVersion: SCHEMA_VERSION,
  apiVersion: "dure.redact/v1",
  kind: "dure.redact.error",
  defaultDeadlineMs: DEFAULT_DEADLINE_MS,
  limits: {
    maxItems: 256,
    maxOutputBytes: MAX_APPLY_RESPONSE_BYTES,
  },
});

function parseApplyPayload(value) {
  if (
    !record(value) ||
    value.schemaVersion !== SCHEMA_VERSION ||
    typeof value.text !== "string" ||
    !Number.isSafeInteger(value.redactedCount) ||
    value.redactedCount < 0 ||
    !record(value.counts) ||
    !Array.isArray(value.rules) ||
    !value.rules.every((rule) => typeof rule === "string")
  ) {
    return null;
  }
  const keys = [
    "homePath",
    "email",
    "login",
    "privateHost",
    "secret",
    "projectPattern",
  ];
  const counts = {};
  for (const key of keys) {
    const count = value.counts[key];
    if (!Number.isSafeInteger(count) || count < 0) return null;
    counts[key] = count;
  }
  return {
    text: value.text,
    redactedCount: value.redactedCount,
    counts,
    rules: value.rules,
    ...(typeof value.projectId === "string" ? { projectId: value.projectId } : {}),
  };
}

function jsonEncodedContentBytes(piece) {
  return Buffer.byteLength(JSON.stringify(piece), "utf8") - 2;
}

export function assertLocalRedactionBackend(backend, fail) {
  if (backend?.profile && backend.profile.transport?.kind !== "local") {
    fail(LOCAL_REDACTION_ONLY_MESSAGE);
  }
}

/** Matches `dure_team::redact::Find::KeyBlock` opening headers:
 * `-----BEGIN <label containing PRIVATE KEY (<= 64 UTF-8 bytes, no newline)>-----`.
 * Returns `{ start, end, header }` or `null`. */
export function findKeyBlockHeader(text, fromIndex = 0) {
  let at = fromIndex;
  for (;;) {
    const begin = text.indexOf(KEY_BLOCK_PREFIX, at);
    if (begin === -1) return null;
    const from = begin + KEY_BLOCK_PREFIX.length;
    const close = text.indexOf("-----", from);
    if (close !== -1) {
      const label = text.slice(from, close);
      if (
        !label.includes("\n") &&
        Buffer.byteLength(label, "utf8") <= MAX_KEY_BLOCK_LABEL_BYTES &&
        label.includes("PRIVATE KEY")
      ) {
        const end = close + 5;
        return { start: begin, end, header: text.slice(begin, end) };
      }
    }
    at = from;
  }
}

function findKeyBlockEnd(text, fromIndex) {
  const endTag = text.indexOf("-----END ", fromIndex);
  if (endTag === -1) return text.length;
  const close = text.indexOf("-----", endTag + 9);
  return close === -1 ? text.length : close + 5;
}

/** Splits a single body line inside an oversized private key block into pieces
 * <= `maxJsonBytes`. Only ever used inside a key block where every byte is
 * redacted unconditionally by `Find::KeyBlock`; plain non-key-block lines are
 * never split mid-line. */
function splitKeyBlockLine(line, maxJsonBytes) {
  const pieces = [];
  let piece = "";
  let pieceBytes = 2;
  for (const ch of line) {
    const chBytes = jsonEncodedContentBytes(ch);
    if (piece.length > 0 && pieceBytes + chBytes > maxJsonBytes) {
      pieces.push(piece);
      piece = "";
      pieceBytes = 2;
    }
    piece += ch;
    pieceBytes += chBytes;
  }
  if (piece.length > 0) pieces.push(piece);
  return pieces;
}

/** Splits `text` into chunks strictly on line boundaries (`\n`) and outside
 * private key blocks (`-----BEGIN ...PRIVATE KEY...-----` through
 * `-----END ...-----` or EOF). Because no redaction rule except `Find::KeyBlock`
 * matches across a line end, every non-key-block chunk is independent with no
 * cross-border splicing. Any single non-key-block line exceeding `maxJsonBytes`
 * is refused fail-closed. */
export function chunkTextForRedaction(text, maxJsonBytes = MAX_CHUNK_JSON_BYTES) {
  const planned = chunkPlanForRedaction(text, maxJsonBytes);
  if (planned.error) {
    throw Object.assign(new Error(planned.error.message), { code: planned.error.code });
  }
  return planned.chunks.map((entry) => entry.text);
}

function splitLines(text) {
  const lines = [];
  let lineStart = 0;
  for (let i = 0; i < text.length; i += 1) {
    if (text[i] === "\n") {
      lines.push(text.slice(lineStart, i + 1));
      lineStart = i + 1;
    }
  }
  if (lineStart < text.length) lines.push(text.slice(lineStart));
  return lines;
}

function chunkPlanForRedaction(text, maxJsonBytes = MAX_CHUNK_JSON_BYTES) {
  if (text.length === 0) return { chunks: [{ text: "" }] };
  if (Buffer.byteLength(JSON.stringify(text), "utf8") <= maxJsonBytes) {
    return { chunks: [{ text }] };
  }

  const lineTooLong = () => ({
    error: {
      code: "backend_projects_output_limit",
      message: LINE_TOO_LONG_MESSAGE,
    },
  });

  const chunks = [];
  let current = "";
  let currentBytes = 2;
  const flush = () => {
    if (current.length > 0) {
      chunks.push({ text: current });
      current = "";
      currentBytes = 2;
    }
  };
  const pushPlain = (plainText) => {
    for (const line of splitLines(plainText)) {
      const lineBytes = jsonEncodedContentBytes(line);
      if (2 + lineBytes > maxJsonBytes) return lineTooLong();
      if (current.length > 0 && currentBytes + lineBytes > maxJsonBytes) flush();
      current += line;
      currentBytes += lineBytes;
    }
    return null;
  };

  let cursor = 0;
  while (cursor < text.length) {
    const found = findKeyBlockHeader(text, cursor);
    if (!found) {
      const err = pushPlain(text.slice(cursor));
      if (err) return err;
      break;
    }
    // Keep any prefix on the opening line (e.g. `PASSWORD="-----BEGIN ...`)
    // together with the key block rather than cutting mid-line.
    const prevNewline = text.lastIndexOf("\n", found.start - 1);
    const lineStart = prevNewline >= cursor ? prevNewline + 1 : cursor;
    if (lineStart > cursor) {
      const err = pushPlain(text.slice(cursor, lineStart));
      if (err) return err;
    }
    const blockEnd = findKeyBlockEnd(text, found.end);
    const nextNewline = text.indexOf("\n", blockEnd);
    const closeLineEnd = nextNewline === -1 ? text.length : nextNewline + 1;
    // Only pull trailing text on the closing line along when it does not begin
    // another key block (e.g. `-----END PRIVATE KEY----------BEGIN PRIVATE KEY-----`).
    const tailHasAnotherKey = findKeyBlockHeader(text.slice(blockEnd, closeLineEnd)) !== null;
    if (!tailHasAnotherKey) {
      const blockWithTail = text.slice(lineStart, closeLineEnd);
      const blockWithTailBytes = jsonEncodedContentBytes(blockWithTail);
      if (2 + blockWithTailBytes <= maxJsonBytes) {
        if (current.length > 0 && currentBytes + blockWithTailBytes > maxJsonBytes) flush();
        current += blockWithTail;
        currentBytes += blockWithTailBytes;
        cursor = closeLineEnd;
        continue;
      }
    }
    const wholeBlock = text.slice(lineStart, blockEnd);
    const wholeBytes = jsonEncodedContentBytes(wholeBlock);
    if (2 + wholeBytes <= maxJsonBytes) {
      if (current.length > 0 && currentBytes + wholeBytes > maxJsonBytes) flush();
      current += wholeBlock;
      currentBytes += wholeBytes;
      cursor = blockEnd;
      continue;
    }
    // Oversized or unclosed key block (> maxJsonBytes): the opening prefix +
    // header must itself fit in one chunk; the body is split with
    // `continuationHeader` so `Find::KeyBlock` redacts every part cleanly.
    const openingHeader = text.slice(lineStart, found.end);
    if (2 + jsonEncodedContentBytes(openingHeader) > maxJsonBytes) {
      return lineTooLong();
    }
    flush();
    const headerPrefix = `${found.header}\n`;
    const headerOverhead = jsonEncodedContentBytes(headerPrefix);
    if (2 + headerOverhead >= maxJsonBytes) return lineTooLong();
    const contLimit = maxJsonBytes - headerOverhead;
    let blockCurrent = openingHeader;
    let blockBytes = 2 + jsonEncodedContentBytes(openingHeader);
    let firstPart = true;
    const flushBlockPart = () => {
      if (blockCurrent.length === 0) return;
      chunks.push(
        firstPart
          ? { text: blockCurrent }
          : { text: blockCurrent, continuationHeader: headerPrefix },
      );
      blockCurrent = "";
      blockBytes = 2;
      firstPart = false;
    };
    for (const blockLine of splitLines(text.slice(found.end, blockEnd))) {
      const limit = firstPart ? maxJsonBytes : contLimit;
      const pieces =
        2 + jsonEncodedContentBytes(blockLine) <= limit
          ? [blockLine]
          : splitKeyBlockLine(blockLine, limit);
      for (const piece of pieces) {
        const pieceBytes = jsonEncodedContentBytes(piece);
        const curLimit = firstPart ? maxJsonBytes : contLimit;
        if (blockCurrent.length > 0 && blockBytes + pieceBytes > curLimit) {
          flushBlockPart();
        }
        blockCurrent += piece;
        blockBytes += pieceBytes;
      }
    }
    flushBlockPart();
    cursor = blockEnd;
  }
  flush();
  return { chunks };
}

/** Fail-closed project selector lookup via `projects.list` + `selectProject`. */
export async function resolveProjectSelectorStrict(
  typed,
  { backend, requestBackend = performBackendProfileRequest } = {},
) {
  if (typeof typed !== "string" || typed === "") {
    return {
      error: {
        code: "backend_projects_request_invalid",
        message: "Project selector cannot be empty.",
      },
    };
  }
  const caps = backend?.profile?.expected?.capabilities;
  const canList = !Array.isArray(caps) || caps.includes("projects.list");
  if (!canList) {
    if (!isDureSlugV1(typed)) {
      return {
        error: {
          code: "backend_projects_request_invalid",
          message: `${JSON.stringify(typed)} is not a project ID (${DURE_SLUG_RULE}).`,
        },
      };
    }
    return { projectId: typed, matchedRegistered: false, listChecked: false };
  }
  const listing = await listProjects({ backend, requestBackend });
  if (listing.error) return { error: listing.error };
  const selected = selectProject(listing.projects ?? [], typed);
  if (selected.error) return { error: selected.error };
  const matchedRegistered = (listing.projects ?? []).some((p) => p.id === selected.projectId);
  return { projectId: selected.projectId, matchedRegistered, listChecked: true };
}

/** Resolves an optional project ID for `dure redact` from `--project`,
 * `--path`, or current directory. Fails closed on backend/transport errors;
 * returns `{ projectId: undefined, unregisteredCwd: true }` when `cwd` is
 * outside any registered project so the caller can inform the user on stderr. */
export async function resolveOptionalProjectId({
  project,
  path,
  noProject = false,
  allowUnregisteredPath = false,
  cwd = process.cwd(),
  backend,
  deadlineMs = DEFAULT_DEADLINE_MS,
  requestBackend = performBackendProfileRequest,
} = {}) {
  if (noProject) return { projectId: undefined, unregisteredCwd: false };
  if (project !== undefined && path !== undefined) {
    return {
      error: {
        code: "backend_projects_request_invalid",
        message: "Give --project or --path, not both.",
      },
    };
  }
  if (project !== undefined) {
    const resolved = await resolveProjectSelectorStrict(project, { backend, requestBackend });
    if (resolved.error) return { error: resolved.error };
    if (resolved.listChecked && !resolved.matchedRegistered) {
      return {
        error: {
          code: "backend_project_not_found",
          message: `No registered project matches ${JSON.stringify(project)}. Run \`dure projects list\` to see registered projects.`,
        },
      };
    }
    if (!isDureSlugV1(resolved.projectId)) {
      return {
        error: {
          code: "backend_projects_request_invalid",
          message: `${JSON.stringify(project)} is not a project ID (${DURE_SLUG_RULE}), and no project of that name was found.`,
        },
      };
    }
    return { projectId: resolved.projectId, unregisteredCwd: false };
  }
  const caps = backend?.profile?.expected?.capabilities;
  const canResolve = !Array.isArray(caps) || caps.includes("projects.resolve");
  if (!canResolve) {
    if (path !== undefined && !allowUnregisteredPath) {
      return {
        error: {
          code: "backend_operation_unsupported",
          message: "This Dure backend cannot resolve project paths yet. Pass --project ID or update Dure.",
        },
      };
    }
    return { projectId: undefined, unregisteredCwd: path === undefined };
  }
  const targetPath = path !== undefined ? resolvePath(cwd, path) : cwd;
  try {
    const response = await requestBackend(
      backend.profile,
      {
        operation: "projects.resolve",
        requiredCapabilities: ["projects.resolve"],
        body: { schemaVersion: 1, path: targetPath },
      },
      { ...backend.transportOptions, deadlineMs },
    );
    const resolvedId = response?.result?.project?.id;
    const displayName = response?.result?.project?.displayName;
    if (typeof resolvedId === "string" && isDureSlugV1(resolvedId)) {
      return {
        projectId: resolvedId,
        ...(typeof displayName === "string" ? { projectDisplayName: displayName } : {}),
        inferredFromCwd: path === undefined,
        unregisteredCwd: false,
      };
    }
    if (path !== undefined && !allowUnregisteredPath) {
      return {
        error: {
          code: "backend_project_not_found",
          message: `No registered project contains ${targetPath}. Register it with \`dure projects register\` or pass --project.`,
        },
      };
    }
    return { projectId: undefined, inferredFromCwd: false, unregisteredCwd: path === undefined };
  } catch (error) {
    return {
      error: {
        code: error?.details?.code ?? error?.code ?? "backend_projects_request_invalid",
        message: error?.details?.remoteMessage ?? error?.message ?? "Could not resolve project path.",
      },
    };
  }
}

/** Applies Dure's built-in private-detail & secret rules plus an optional
 * project redaction profile via this computer's local backend. Never sends
 * text to another computer over SSH. */
export async function applyRedaction({
  text,
  projectId,
  backend,
  deadlineMs = APPLY_DEADLINE_MS,
  requestBackend = performBackendProfileRequest,
  verbose = false,
  maxChunkJsonBytes = MAX_CHUNK_JSON_BYTES,
} = {}) {
  const startedAt = Date.now();
  if (typeof text !== "string") {
    return {
      ok: false,
      error: {
        code: "backend_projects_request_invalid",
        message: "Redaction input must be UTF-8 text.",
      },
    };
  }
  if (Buffer.byteLength(text, "utf8") > MAX_CLI_REDACT_INPUT_BYTES) {
    return {
      ok: false,
      error: {
        code: "backend_projects_output_limit",
        message: "Input exceeds the 2 MiB redaction limit.",
      },
    };
  }
  if (projectId !== undefined && !isDureSlugV1(projectId)) {
    return {
      ok: false,
      error: {
        code: "backend_projects_request_invalid",
        message: `Invalid project ID ${JSON.stringify(projectId)}.`,
      },
    };
  }
  const profile = backend?.profile;
  if (backend?.error || !profile) {
    const failed = backendErrorReport("redact", backend?.error, profile, startedAt, deadlineMs);
    return { ok: false, error: failed.error };
  }
  if (profile.transport?.kind !== "local") {
    return {
      ok: false,
      error: {
        code: "backend_projects_request_invalid",
        message: LOCAL_REDACTION_ONLY_MESSAGE,
      },
    };
  }
  const unsupported = backendCapabilityUnsupported(
    backend,
    PROJECT_REDACTION_CAPABILITY,
    "redact text with Dure's redaction engine",
  );
  if (unsupported) return { ok: false, error: unsupported };

  let lastBackendInfo;
  const applyOne = async (chunk) => {
    let response;
    try {
      response = await requestBackend(
        profile,
        {
          operation: "project_redaction.apply",
          requiredCapabilities: [PROJECT_REDACTION_CAPABILITY],
          body: {
            schemaVersion: SCHEMA_VERSION,
            ...(projectId !== undefined ? { projectId } : {}),
            text: chunk,
          },
        },
        {
          ...backend.transportOptions,
          deadlineMs,
          maxResponseBytes: MAX_APPLY_RESPONSE_BYTES,
        },
      );
    } catch (error) {
      const failed = backendErrorReport("redact", error, profile, startedAt, deadlineMs);
      return { error: failed.error };
    }
    const parsed = parseApplyPayload(response?.result);
    if (!parsed) {
      return {
        error: {
          code: "backend_projects_payload_invalid",
          message: "The backend returned an unreadable redaction response.",
        },
      };
    }
    lastBackendInfo = response.backend;
    return { parsed };
  };

  const planned = chunkPlanForRedaction(text, maxChunkJsonBytes);
  if (planned.error) return { ok: false, error: planned.error };

  const totalCounts = {
    homePath: 0,
    email: 0,
    login: 0,
    privateHost: 0,
    secret: 0,
    projectPattern: 0,
  };
  const rules = new Set();
  const redactedParts = [];
  let totalRedacted = 0;

  for (const item of planned.chunks) {
    const payload = item.continuationHeader ? item.continuationHeader + item.text : item.text;
    const res = await applyOne(payload);
    if (res.error) return { ok: false, error: res.error };
    let redactedText = res.parsed.text;
    if (item.continuationHeader && redactedText.startsWith(REDACTED_MARKER)) {
      redactedText = redactedText.slice(REDACTED_MARKER.length);
    }
    redactedParts.push(redactedText);
    totalRedacted += res.parsed.redactedCount;
    for (const key of Object.keys(totalCounts)) {
      totalCounts[key] += res.parsed.counts[key];
    }
    for (const rule of res.parsed.rules) rules.add(rule);
  }

  return {
    ok: true,
    text: redactedParts.join(""),
    redactedCount: totalRedacted,
    counts: totalCounts,
    rules: [...rules].sort(),
    ...(projectId !== undefined ? { projectId } : {}),
    source: {
      kind: "backend_profile",
      appDaemonRequired: false,
      profileId: profile.id,
      transportKind: profile.transport.kind,
      ...(lastBackendInfo ? { backend: backendSourceSummary(lastBackendInfo, { verbose }) } : {}),
    },
  };
}

/** Shared helper for `dure runs show --redact`: redacts both successful and
 * failed reports so an error report never leaks raw private details. */
export async function redactRunsShowOutput(
  formatted,
  {
    report,
    backend,
    opts,
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    fail,
    stderr = process.stderr,
  },
) {
  const projectId = report?.runtime?.projectionContext?.project?.projectId ?? report?.run?.projectId;
  const projectName = report?.agent?.project;
  const projectPath = report?.runtime?.projectionContext?.project?.rootPath;
  if (report?.ok || opts?.project || projectId || projectName || projectPath) {
    return redactCliOutput(formatted, {
      projectId,
      projectName,
      projectPath,
      opts,
      backend,
      resolveBackend,
      requestBackend,
      fail,
    });
  }
  stderr.write(
    "Note: could not identify a project for this failed output; applied built-in redaction rules only. Pass --project <id> to apply a project profile.\n",
  );
  const applied = await applyRedaction({
    text: formatted,
    projectId: undefined,
    backend,
    requestBackend,
  });
  if (!applied.ok) fail(`${applied.error.remoteCode ?? applied.error.code}: ${applied.error.message}`);
  return applied.text;
}

/** Shared helper for `--redact` on `dure read`, `dure transcript`, and
 * `dure runs show`. Always redacts locally (never sends text over SSH), never
 * falls back to caller's cwd when the target's project is unknown, and refuses
 * when a target path/name does not match a registered project. */
export async function redactCliOutput(
  text,
  {
    projectId,
    projectName,
    projectPath,
    opts,
    backend: providedBackend,
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    fail,
  },
) {
  const backend = providedBackend ?? await resolveBackend({ backendSpecified: true, backend: "local" });
  if (backend?.error || !backend?.profile) {
    fail(backend?.error?.message ?? "No local backend profile is available for --redact.");
  }
  if (backend.profile.transport?.kind !== "local") {
    fail(LOCAL_REDACTION_ONLY_MESSAGE);
  }

  let resolvedProjectId;
  if (opts?.project) {
    const explicit = await resolveProjectSelectorStrict(opts.project, { backend, requestBackend });
    if (explicit.error) fail(`${explicit.error.code}: ${explicit.error.message}`);
    if (!explicit.matchedRegistered) {
      fail(
        `backend_project_not_found: No registered project matches ${JSON.stringify(opts.project)}. Pass --project <id> from \`dure projects list\`.`,
      );
    }
    resolvedProjectId = explicit.projectId;
  } else if (projectId) {
    resolvedProjectId = projectId;
  } else {
    if (projectPath) {
      const resolved = await resolveOptionalProjectId({
        path: projectPath,
        allowUnregisteredPath: true,
        backend,
        requestBackend,
      });
      if (resolved.error) fail(`${resolved.error.code}: ${resolved.error.message}`);
      resolvedProjectId = resolved.projectId;
    }
    if (!resolvedProjectId && projectName) {
      const matched = await resolveProjectSelectorStrict(projectName, { backend, requestBackend });
      if (matched.error) fail(`${matched.error.code}: ${matched.error.message}`);
      if (matched.matchedRegistered) resolvedProjectId = matched.projectId;
    }
    if (!resolvedProjectId) {
      const detail = projectPath || projectName
        ? `No registered project matches ${JSON.stringify(projectPath ?? projectName)}`
        : "Could not determine which project this output belongs to";
      fail(
        `${detail}. Pass --project <id> so Dure applies that project's redaction profile (or pipe through \`dure redact --no-project\` for built-in rules only).`,
      );
    }
  }

  const applied = await applyRedaction({
    text,
    projectId: resolvedProjectId,
    backend,
    requestBackend,
  });
  if (!applied.ok) fail(`${applied.error.remoteCode ?? applied.error.code}: ${applied.error.message}`);
  return applied.text;
}

/** Formats the `dure read --follow` header label, redacting agent/project names
 * when `--redact` is active so private project or agent names never leak. */
export async function formatFollowHeaderLabel(readLabel, { shortId, redact, redactText }) {
  const rawLabel =
    typeof readLabel === "string"
      ? shortId(readLabel)
      : `${readLabel.name} · ${readLabel.project}`;
  return redact ? await redactText(rawLabel) : rawLabel;
}

/** Reads a regular strict UTF-8 file up to `maxBytes` without blocking on FIFOs. */
export function readBoundedRegularFile(path, maxBytes) {
  let fd;
  try {
    fd = openSync(path, constants.O_RDONLY | (constants.O_NONBLOCK ?? 0));
  } catch {
    return { error: `No file can be read at ${path}.` };
  }
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile()) return { error: `${path} is not a regular file.` };
    if (stat.size > maxBytes) {
      return { error: `${path} exceeds the ${maxBytes}-byte limit.` };
    }
    const chunks = [];
    let total = 0;
    const buffer = Buffer.alloc(Math.min(65_536, Math.max(1024, maxBytes)));
    for (;;) {
      const read = readSync(fd, buffer, 0, buffer.length, null);
      if (read === 0) break;
      total += read;
      if (total > maxBytes) {
        return { error: `${path} exceeds the ${maxBytes}-byte limit.` };
      }
      chunks.push(Buffer.from(buffer.subarray(0, read)));
    }
    try {
      return { text: UTF8_STRICT.decode(Buffer.concat(chunks, total)) };
    } catch {
      return { error: `${path} is not valid UTF-8 text.` };
    }
  } catch {
    return { error: `Could not read ${path}.` };
  } finally {
    closeSync(fd);
  }
}

/** Reads strict UTF-8 from `stream` up to `maxBytes`. */
export async function readBoundedStream(stream, maxBytes) {
  const chunks = [];
  let total = 0;
  try {
    for await (const raw of stream) {
      const chunk = Buffer.isBuffer(raw) ? raw : Buffer.from(raw, "utf8");
      total += chunk.length;
      if (total > maxBytes) {
        return { error: `Standard input exceeds the ${maxBytes}-byte limit.` };
      }
      chunks.push(chunk);
    }
  } catch {
    return { error: "Could not read standard input." };
  }
  try {
    return { text: UTF8_STRICT.decode(Buffer.concat(chunks, total)) };
  } catch {
    return { error: "Standard input is not valid UTF-8 text." };
  }
}
