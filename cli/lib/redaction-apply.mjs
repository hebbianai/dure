// Shared CLI redaction application, PEM-safe chunking + boundary-seam pass,
// bounded strict-UTF-8 file/stdin readers, and fail-closed project resolution
// for `dure redact` and `--redact` output flags (#5696).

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
 * call. Bounded to 48 KiB so even worst-case 21x literal expansion stays well
 * within the 2 MiB backend response frame. */
const MAX_CHUNK_JSON_BYTES = 48 * 1024;
const MAX_APPLY_RESPONSE_BYTES = 2 * 1024 * 1024;
/** Overlap window bytes taken from each side of a chunk boundary for the
 * seam-redaction pass (catches multi-line secrets up to 4 KiB and split tokens
 * or PEM blocks that straddle a chunk boundary). */
const SEAM_SIDE_BYTES = 8 * 1024;

const UTF8_STRICT = new TextDecoder("utf-8", { fatal: true });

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
    "projectSecret",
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

/** Splits an oversized single line into pieces <= `maxJsonBytes`, preferring
 * whitespace/delimiter boundaries over mid-token splits. */
function splitOversizedLine(line, maxJsonBytes) {
  const pieces = [];
  let start = 0;
  while (start < line.length) {
    // Accumulate tokens separated by whitespace or common structural delimiters.
    let piece = "";
    let pieceBytes = 2;
    let cursor = start;
    while (cursor < line.length) {
      let next = cursor;
      while (next < line.length && !/[\s,;|]/.test(line[next])) next += 1;
      if (next < line.length) next += 1; // include delimiter
      const seg = line.slice(cursor, next);
      const segBytes = jsonEncodedContentBytes(seg);
      if (piece.length > 0 && pieceBytes + segBytes > maxJsonBytes) break;
      if (2 + segBytes <= maxJsonBytes) {
        piece += seg;
        pieceBytes += segBytes;
        cursor = next;
        continue;
      }
      // Single delimiter-free token larger than maxJsonBytes: split on code points.
      for (const ch of seg) {
        const chBytes = jsonEncodedContentBytes(ch);
        if (piece.length > 0 && pieceBytes + chBytes > maxJsonBytes) {
          pieces.push(piece);
          piece = "";
          pieceBytes = 2;
        }
        piece += ch;
        pieceBytes += chBytes;
      }
      cursor = next;
      break;
    }
    if (piece.length > 0) pieces.push(piece);
    start = cursor;
  }
  return pieces;
}

/** Groups lines into logical units, keeping PEM private key blocks together
 * whenever they fit within `maxJsonBytes`. */
function logicalUnits(text, maxJsonBytes) {
  const lines = [];
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    if (text[i] === "\n") {
      lines.push(text.slice(start, i + 1));
      start = i + 1;
    }
  }
  if (start < text.length) lines.push(text.slice(start));

  const units = [];
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (line.includes("-----BEGIN ") && line.includes("PRIVATE KEY-----")) {
      let block = line;
      let blockBytes = 2 + jsonEncodedContentBytes(line);
      let j = i + 1;
      let closed = false;
      while (j < lines.length) {
        const nextBytes = jsonEncodedContentBytes(lines[j]);
        if (blockBytes + nextBytes > maxJsonBytes) break;
        block += lines[j];
        blockBytes += nextBytes;
        if (lines[j].includes("-----END ")) {
          closed = true;
          j += 1;
          break;
        }
        j += 1;
      }
      if (closed || blockBytes <= maxJsonBytes) {
        units.push(block);
        i = j - 1;
        continue;
      }
    }
    units.push(line);
  }
  return units;
}

/** Splits `text` into chunks whose JSON-encoded representation stays under
 * `maxJsonBytes`, preserving line and PEM block boundaries whenever possible. */
export function chunkTextForRedaction(text, maxJsonBytes = MAX_CHUNK_JSON_BYTES) {
  if (text.length === 0) return [""];
  if (Buffer.byteLength(JSON.stringify(text), "utf8") <= maxJsonBytes) return [text];
  const chunks = [];
  let current = "";
  let currentBytes = 2; // surrounding quotes
  const pushPiece = (piece) => {
    const pieceBytes = jsonEncodedContentBytes(piece);
    if (current.length > 0 && currentBytes + pieceBytes > maxJsonBytes) {
      chunks.push(current);
      current = "";
      currentBytes = 2;
    }
    if (2 + pieceBytes <= maxJsonBytes) {
      current += piece;
      currentBytes += pieceBytes;
      return;
    }
    for (const sub of splitOversizedLine(piece, maxJsonBytes)) {
      const subBytes = jsonEncodedContentBytes(sub);
      if (current.length > 0 && currentBytes + subBytes > maxJsonBytes) {
        chunks.push(current);
        current = "";
        currentBytes = 2;
      }
      current += sub;
      currentBytes += subBytes;
    }
  };
  for (const unit of logicalUnits(text, maxJsonBytes)) {
    pushPiece(unit);
  }
  if (current.length > 0) chunks.push(current);
  return chunks;
}

/** Slices at most `maxBytes` UTF-8 bytes from the end of `str` without
 * splitting surrogate pairs or cutting inside a `[redacted...]` marker. */
function tailSlice(str, maxBytes) {
  if (Buffer.byteLength(str, "utf8") <= maxBytes) return { prefix: "", tail: str };
  let bytes = 0;
  let cut = str.length;
  for (let i = str.length - 1; i >= 0; i -= 1) {
    let code = str.charCodeAt(i);
    let stepStart = i;
    if (code >= 0xdc00 && code <= 0xdfff && i > 0) {
      const hi = str.charCodeAt(i - 1);
      if (hi >= 0xd800 && hi <= 0xdbff) {
        stepStart = i - 1;
        code = 0x10000 + ((hi - 0xd800) << 10) + (code - 0xdc00);
        i -= 1;
      }
    }
    const chBytes = code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    if (bytes + chBytes > maxBytes) break;
    bytes += chBytes;
    cut = stepStart;
  }
  // Avoid cutting inside a `[redacted...]` marker if one straddles `cut`.
  const open = str.lastIndexOf("[redacted", cut);
  if (open !== -1 && open < cut) {
    const close = str.indexOf("]", open);
    if (close >= cut) cut = close + 1;
  }
  return { prefix: str.slice(0, cut), tail: str.slice(cut) };
}

/** Slices at most `maxBytes` UTF-8 bytes from the start of `str` without
 * splitting surrogate pairs or cutting inside a `[redacted...]` marker. */
function headSlice(str, maxBytes) {
  if (Buffer.byteLength(str, "utf8") <= maxBytes) return { head: str, suffix: "" };
  let bytes = 0;
  let cut = 0;
  for (let i = 0; i < str.length; i += 1) {
    let code = str.charCodeAt(i);
    let stepEnd = i + 1;
    if (code >= 0xd800 && code <= 0xdbff && i + 1 < str.length) {
      const lo = str.charCodeAt(i + 1);
      if (lo >= 0xdc00 && lo <= 0xdfff) {
        stepEnd = i + 2;
        code = 0x10000 + ((code - 0xd800) << 10) + (lo - 0xdc00);
        i += 1;
      }
    }
    const chBytes = code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    if (bytes + chBytes > maxBytes) break;
    bytes += chBytes;
    cut = stepEnd;
  }
  // Avoid cutting inside a `[redacted...]` marker if one straddles `cut`.
  const open = str.lastIndexOf("[redacted", cut);
  if (open !== -1 && open < cut) {
    const close = str.indexOf("]", open);
    if (close >= cut) cut = open;
  }
  return { head: str.slice(0, cut), suffix: str.slice(cut) };
}

/** Fail-closed project selector lookup via `projects.list` + `selectProject`.
 * Never silently swallows `projects.list` failures. */
export async function resolveProjectSelectorStrict(
  typed,
  { backend, requestBackend = performBackendProfileRequest } = {},
) {
  if (typeof typed !== "string" || typed === "") {
    return {
      error: {
        code: "redact_request_invalid",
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
          code: "redact_request_invalid",
          message: `${JSON.stringify(typed)} is not a project ID (${DURE_SLUG_RULE}).`,
        },
      };
    }
    return { projectId: typed, matchedRegistered: false };
  }
  const listing = await listProjects({ backend, requestBackend });
  if (listing.error) {
    return { error: listing.error };
  }
  const selected = selectProject(listing.projects ?? [], typed);
  if (selected.error) return { error: selected.error };
  const matchedRegistered = (listing.projects ?? []).some((p) => p.id === selected.projectId);
  return { projectId: selected.projectId, matchedRegistered };
}

/** Resolves an optional project ID for redaction from `--project`, `--path`,
 * or current directory. Fails closed on backend/transport errors; returns
 * `{ projectId: undefined }` only when no project legitimately applies. */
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
  if (noProject) return { projectId: undefined };
  if (project !== undefined && path !== undefined) {
    return { error: { code: "redact_request_invalid", message: "Give --project or --path, not both." } };
  }
  if (project !== undefined) {
    const resolved = await resolveProjectSelectorStrict(project, { backend, requestBackend });
    if (resolved.error) return { error: resolved.error };
    if (!isDureSlugV1(resolved.projectId)) {
      return {
        error: {
          code: "redact_request_invalid",
          message: `${JSON.stringify(project)} is not a project ID (${DURE_SLUG_RULE}), and no project of that name was found.`,
        },
      };
    }
    return { projectId: resolved.projectId };
  }
  if (path === undefined && backend?.profile?.transport?.kind === "ssh") {
    // Local cwd does not belong to a remote SSH backend's filesystem.
    return { projectId: undefined };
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
    return { projectId: undefined };
  }
  const targetPath = path !== undefined
    ? (backend?.profile?.transport?.kind === "ssh" ? path : resolvePath(cwd, path))
    : cwd;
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
    if (typeof resolvedId === "string" && isDureSlugV1(resolvedId)) {
      return { projectId: resolvedId };
    }
    if (path !== undefined && !allowUnregisteredPath) {
      return {
        error: {
          code: "backend_project_unknown",
          message: `No registered project contains ${targetPath}. Register it with \`dure projects register\` or pass --project.`,
        },
      };
    }
    return { projectId: undefined };
  } catch (error) {
    return {
      error: {
        code: error?.details?.code ?? error?.code ?? "redact_project_resolve_failed",
        message: error?.details?.remoteMessage ?? error?.message ?? "Could not resolve project path.",
      },
    };
  }
}

/** Applies Dure's built-in private-detail & secret rules plus an optional
 * project redaction profile via the selected backend. */
export async function applyRedaction({
  text,
  projectId,
  backend,
  deadlineMs = APPLY_DEADLINE_MS,
  requestBackend = performBackendProfileRequest,
  verbose = false,
  maxChunkJsonBytes = MAX_CHUNK_JSON_BYTES,
  seamSideBytes = SEAM_SIDE_BYTES,
} = {}) {
  const startedAt = Date.now();
  if (typeof text !== "string") {
    return {
      ok: false,
      error: { code: "redact_request_invalid", message: "Redaction input must be UTF-8 text." },
    };
  }
  if (Buffer.byteLength(text, "utf8") > MAX_CLI_REDACT_INPUT_BYTES) {
    return {
      ok: false,
      error: {
        code: "redact_input_too_large",
        message: "Input exceeds the 2 MiB redaction limit.",
      },
    };
  }
  if (projectId !== undefined && !isDureSlugV1(projectId)) {
    return {
      ok: false,
      error: {
        code: "redact_request_invalid",
        message: `Invalid project ID ${JSON.stringify(projectId)}.`,
      },
    };
  }
  const profile = backend?.profile;
  if (backend?.error || !profile) {
    const failed = backendErrorReport("redact", backend?.error, profile, startedAt, deadlineMs);
    return { ok: false, error: failed.error };
  }
  const unsupported = backendCapabilityUnsupported(
    backend,
    PROJECT_REDACTION_CAPABILITY,
    "redact text with Dure's redaction engine",
  );
  if (unsupported) {
    return { ok: false, error: unsupported };
  }

  const totalCounts = {
    homePath: 0,
    email: 0,
    login: 0,
    privateHost: 0,
    secret: 0,
    projectPattern: 0,
    projectSecret: 0,
  };
  const rules = new Set();
  let totalRedacted = 0;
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
          code: "redact_payload_invalid",
          message: "The backend returned an unreadable redaction response.",
        },
      };
    }
    lastBackendInfo = response.backend;
    return { parsed };
  };

  const accumulate = (parsed) => {
    totalRedacted += parsed.redactedCount;
    for (const key of Object.keys(totalCounts)) {
      totalCounts[key] += parsed.counts[key];
    }
    for (const rule of parsed.rules) rules.add(rule);
  };

  const chunks = chunkTextForRedaction(text, maxChunkJsonBytes);
  const parts = [];
  for (const chunk of chunks) {
    const res = await applyOne(chunk);
    if (res.error) return { ok: false, error: res.error };
    parts.push(res.parsed.text);
    accumulate(res.parsed);
  }

  // Seam-window pass across chunk boundaries: catches multi-line secrets, split
  // PEM blocks, or tokens that straddled a chunk split without altering clean
  // boundaries (because redaction is idempotent).
  for (let i = 1; i < parts.length; i += 1) {
    const left = tailSlice(parts[i - 1], seamSideBytes);
    const right = headSlice(parts[i], seamSideBytes);
    const seam = left.tail + right.head;
    if (seam.length === 0) continue;
    const res = await applyOne(seam);
    if (res.error) return { ok: false, error: res.error };
    if (res.parsed.redactedCount > 0) {
      parts[i - 1] = left.prefix + res.parsed.text;
      parts[i] = right.suffix;
      accumulate(res.parsed);
    }
  }

  return {
    ok: true,
    text: parts.join(""),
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

/** Shared helper for `--redact` on `dure read`, `dure transcript`, and
 * `dure runs show`. Calls `fail(message)` on any backend or fail-closed error. */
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
  const backend = providedBackend ?? await resolveBackend(opts ?? {});
  if (backend?.error || !backend?.profile) {
    fail(backend?.error?.message ?? "No backend profile is available for --redact.");
  }
  let resolvedProjectId = projectId;
  if (!resolvedProjectId && projectPath) {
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
  if (!resolvedProjectId && !projectPath && !projectName) {
    const resolved = await resolveOptionalProjectId({ backend, requestBackend });
    if (resolved.error) fail(`${resolved.error.code}: ${resolved.error.message}`);
    resolvedProjectId = resolved.projectId;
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
