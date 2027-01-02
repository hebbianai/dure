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
 * call. Bounded to 48 KiB so even worst-case 21x literal expansion stays well
 * within the 2 MiB backend response frame. */
const MAX_CHUNK_JSON_BYTES = 48 * 1024;
const MAX_APPLY_RESPONSE_BYTES = 2 * 1024 * 1024;
/** Maximum raw bytes checked from each side of a chunk boundary. */
const BORDER_SIDE_BYTES = 4 * 1024;
/** Matches `dure_team::redact::MAX_LABEL`. */
const MAX_KEY_BLOCK_LABEL_BYTES = 64;
const KEY_BLOCK_PREFIX = "-----BEGIN ";
const REDACTED_MARKER = "[redacted]";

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

/** Splits an oversized single line into pieces <= `maxJsonBytes`, preferring
 * whitespace/delimiter boundaries over mid-token splits. */
function splitOversizedLine(line, maxJsonBytes) {
  const pieces = [];
  let start = 0;
  while (start < line.length) {
    let piece = "";
    let pieceBytes = 2;
    let cursor = start;
    while (cursor < line.length) {
      let next = cursor;
      while (next < line.length && !/[\s,;|]/.test(line[next])) next += 1;
      if (next < line.length) next += 1;
      const seg = line.slice(cursor, next);
      const segBytes = jsonEncodedContentBytes(seg);
      if (piece.length > 0 && pieceBytes + segBytes > maxJsonBytes) break;
      if (2 + segBytes <= maxJsonBytes) {
        piece += seg;
        pieceBytes += segBytes;
        cursor = next;
        continue;
      }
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

/** Splits `text` into chunks whose JSON-encoded representation stays under
 * `maxJsonBytes`, keeping private key blocks (`-----BEGIN ...PRIVATE KEY...-----`
 * through `-----END ...-----`, including PGP PRIVATE KEY BLOCK) intact whenever
 * they fit. Key blocks larger than `maxJsonBytes` (or unclosed across chunks)
 * carry `continuationHeader` on continuation chunks so the backend redacts the
 * entire block without leaking its tail. */
export function chunkTextForRedaction(text, maxJsonBytes = MAX_CHUNK_JSON_BYTES) {
  return chunkPlanForRedaction(text, maxJsonBytes).map((entry) => entry.text);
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
  if (text.length === 0) return [{ text: "" }];
  if (Buffer.byteLength(JSON.stringify(text), "utf8") <= maxJsonBytes) return [{ text }];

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
      if (current.length > 0 && currentBytes + lineBytes > maxJsonBytes) flush();
      if (2 + lineBytes <= maxJsonBytes) {
        current += line;
        currentBytes += lineBytes;
        continue;
      }
      for (const sub of splitOversizedLine(line, maxJsonBytes)) {
        const subBytes = jsonEncodedContentBytes(sub);
        if (current.length > 0 && currentBytes + subBytes > maxJsonBytes) flush();
        current += sub;
        currentBytes += subBytes;
      }
    }
  };

  let cursor = 0;
  while (cursor < text.length) {
    const found = findKeyBlockHeader(text, cursor);
    if (!found) {
      pushPlain(text.slice(cursor));
      break;
    }
    if (found.start > cursor) {
      pushPlain(text.slice(cursor, found.start));
    }
    const blockEnd = findKeyBlockEnd(text, found.end);
    const wholeBlock = text.slice(found.start, blockEnd);
    const wholeBytes = jsonEncodedContentBytes(wholeBlock);
    if (2 + wholeBytes <= maxJsonBytes) {
      if (current.length > 0 && currentBytes + wholeBytes > maxJsonBytes) flush();
      current += wholeBlock;
      currentBytes += wholeBytes;
      cursor = blockEnd;
      continue;
    }
    // Oversized or unclosed key block (> maxJsonBytes): flush prior text, then
    // split ONLY the key block across chunks while tagging continuation chunks
    // with the exact opening header so the backend redacts every part cleanly.
    flush();
    const headerPrefix = `${found.header}\n`;
    const headerOverhead = jsonEncodedContentBytes(headerPrefix);
    const contLimit = Math.max(64, maxJsonBytes - headerOverhead);
    let blockCurrent = "";
    let blockBytes = 2;
    let firstPart = true;
    const flushBlockPart = () => {
      if (blockCurrent.length === 0) return;
      chunks.push(
        firstPart
          ? { text: blockCurrent, isKeyBlockPart: true }
          : { text: blockCurrent, isKeyBlockPart: true, continuationHeader: headerPrefix },
      );
      blockCurrent = "";
      blockBytes = 2;
      firstPart = false;
    };
    for (const blockLine of splitLines(wholeBlock)) {
      const limit = firstPart ? maxJsonBytes : contLimit;
      const pieces =
        2 + jsonEncodedContentBytes(blockLine) <= limit
          ? [blockLine]
          : splitOversizedLine(blockLine, limit);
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
  return chunks;
}

/** Slices at most `maxBytes` UTF-8 bytes from the end of raw `str` without
 * splitting surrogate pairs. */
function rawTailSlice(str, maxBytes) {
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
  return { prefix: str.slice(0, cut), tail: str.slice(cut) };
}

/** Slices at most `maxBytes` UTF-8 bytes from the start of raw `str` without
 * splitting surrogate pairs. */
function rawHeadSlice(str, maxBytes) {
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
  return { head: str.slice(0, cut), suffix: str.slice(cut) };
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
    if (typeof resolvedId === "string" && isDureSlugV1(resolvedId)) {
      return { projectId: resolvedId, unregisteredCwd: false };
    }
    if (path !== undefined && !allowUnregisteredPath) {
      return {
        error: {
          code: "backend_project_not_found",
          message: `No registered project contains ${targetPath}. Register it with \`dure projects register\` or pass --project.`,
        },
      };
    }
    return { projectId: undefined, unregisteredCwd: path === undefined };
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
  borderSideBytes = BORDER_SIDE_BYTES,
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

  const plan = chunkPlanForRedaction(text, maxChunkJsonBytes);
  // Each segment stores `{ raw, parsed, continuationHeader }` so border checks
  // always inspect the unmodified RAW text of both sides, never text already
  // altered by an earlier rule.
  const segments = [];
  for (const item of plan) {
    const payload = item.continuationHeader ? item.continuationHeader + item.text : item.text;
    const res = await applyOne(payload);
    if (res.error) return { ok: false, error: res.error };
    let redactedText = res.parsed.text;
    if (item.continuationHeader) {
      // Collapse the continuation key-block's leading `[redacted]` into the
      // previous segment's trailing `[redacted]` so one block emits one marker.
      if (redactedText.startsWith(REDACTED_MARKER)) {
        redactedText = redactedText.slice(REDACTED_MARKER.length);
      }
    }
    segments.push({
      raw: item.text,
      isKeyBlockPart: Boolean(item.isKeyBlockPart),
      continuationHeader: item.continuationHeader,
      parsed: { ...res.parsed, text: redactedText },
    });
  }

  // Raw-text border check between every pair of non-key-block segments:
  // detects any rule/secret spanning the chunk boundary even when one side was
  // partially altered by another rule (e.g. an email or PASSWORD=).
  for (let i = 1; i < segments.length; i += 1) {
    if (segments[i - 1].isKeyBlockPart || segments[i].isKeyBlockPart) continue;
    const leftRaw = rawTailSlice(segments[i - 1].raw, borderSideBytes);
    const rightRaw = rawHeadSlice(segments[i].raw, borderSideBytes);
    if (leftRaw.tail.length === 0 || rightRaw.head.length === 0) continue;

    const [leftOnly, rightOnly, joined] = await Promise.all([
      applyOne(leftRaw.tail),
      applyOne(rightRaw.head),
      applyOne(leftRaw.tail + rightRaw.head),
    ]);
    if (leftOnly.error) return { ok: false, error: leftOnly.error };
    if (rightOnly.error) return { ok: false, error: rightOnly.error };
    if (joined.error) return { ok: false, error: joined.error };

    if (joined.parsed.text === leftOnly.parsed.text + rightOnly.parsed.text) {
      continue;
    }

    // Something crossed the chunk boundary in the raw text. Re-redact the
    // outer prefix/suffix cleanly and splice the raw-redacted border in place.
    const prefixRes = leftRaw.prefix.length > 0 ? await applyOne(leftRaw.prefix) : null;
    if (prefixRes?.error) return { ok: false, error: prefixRes.error };
    const suffixRes = rightRaw.suffix.length > 0 ? await applyOne(rightRaw.suffix) : null;
    if (suffixRes?.error) return { ok: false, error: suffixRes.error };

    // Verify neither inner cut itself splits another secret; fail closed if a
    // single unbroken secret spans wider than the border window.
    if (leftRaw.prefix.length > 0) {
      const innerLeft = rawTailSlice(leftRaw.prefix, borderSideBytes);
      const innerRight = rawHeadSlice(leftRaw.tail, borderSideBytes);
      const [a, b, ab] = await Promise.all([
        applyOne(innerLeft.tail),
        applyOne(innerRight.head),
        applyOne(innerLeft.tail + innerRight.head),
      ]);
      if (a.error || b.error || ab.error) {
        return { ok: false, error: (a.error ?? b.error ?? ab.error) };
      }
      if (ab.parsed.text !== a.parsed.text + b.parsed.text) {
        return {
          ok: false,
          error: {
            code: "backend_projects_output_limit",
            message: "A continuous secret spans more than the per-request redaction border limit.",
          },
        };
      }
    }
    if (rightRaw.suffix.length > 0) {
      const innerLeft = rawTailSlice(rightRaw.head, borderSideBytes);
      const innerRight = rawHeadSlice(rightRaw.suffix, borderSideBytes);
      const [a, b, ab] = await Promise.all([
        applyOne(innerLeft.tail),
        applyOne(innerRight.head),
        applyOne(innerLeft.tail + innerRight.head),
      ]);
      if (a.error || b.error || ab.error) {
        return { ok: false, error: (a.error ?? b.error ?? ab.error) };
      }
      if (ab.parsed.text !== a.parsed.text + b.parsed.text) {
        return {
          ok: false,
          error: {
            code: "backend_projects_output_limit",
            message: "A continuous secret spans more than the per-request redaction border limit.",
          },
        };
      }
    }

    const combine = (a, b) => {
      if (!a) return b;
      const counts = {};
      for (const key of Object.keys(b.counts)) counts[key] = a.counts[key] + b.counts[key];
      return {
        text: a.text + b.text,
        redactedCount: a.redactedCount + b.redactedCount,
        counts,
        rules: [...new Set([...a.rules, ...b.rules])],
      };
    };
    segments[i - 1] = {
      raw: leftRaw.prefix + leftRaw.tail + rightRaw.head,
      parsed: combine(prefixRes?.parsed, joined.parsed),
    };
    segments[i] = {
      raw: rightRaw.suffix,
      parsed: suffixRes?.parsed ?? {
        text: "",
        redactedCount: 0,
        counts: { homePath: 0, email: 0, login: 0, privateHost: 0, secret: 0, projectPattern: 0 },
        rules: [],
      },
    };
  }

  const totalCounts = {
    homePath: 0,
    email: 0,
    login: 0,
    privateHost: 0,
    secret: 0,
    projectPattern: 0,
  };
  const rules = new Set();
  let totalRedacted = 0;
  for (const seg of segments) {
    totalRedacted += seg.parsed.redactedCount;
    for (const key of Object.keys(totalCounts)) {
      totalCounts[key] += seg.parsed.counts[key];
    }
    for (const rule of seg.parsed.rules) rules.add(rule);
  }

  return {
    ok: true,
    text: segments.map((s) => s.parsed.text).join(""),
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
