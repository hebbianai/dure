import { pendingPresentation, pendingRequestText, permissionFilesText, presentPendingAnswer } from "./contracts/agent-pending-presentation.mjs";
import { inputTakenAgain } from "./contracts/agent-input-shown-once.mjs";
import { bodyAsGiven } from "./contracts/agent-notice-words.mjs";
import { waitingPrompts } from "./contracts/agent-prompt-take-up.mjs";
import { commandWithInstructions, readConversationSummary, summarizedPrompt } from "./contracts/conversation-summary.mjs";
import {
  cloudContactLost,
  parkedLaunchReason,
  sessionExitCopy,
  sessionExitEnglish,
  sessionExitReason,
} from "./contracts/agent-session-exit.mjs";
import { splitPromptAttachments } from "./contracts/prompt-attachments.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";

const AGENT_TRANSCRIPT_SCHEMA_VERSION = 1;
export const AGENT_TRANSCRIPT_ENTRY_LIMITS = Object.freeze([20, 50]);

const PAGE_ROWS = 128;
const MAX_PAGES = 1_024;
/** The most messages one provider read may hold to be projected. */
export const AGENT_TRANSCRIPT_MAX_ENTRIES = 10_000;
const MAX_OUTPUT_BYTES = 16 * 1024 * 1024;
const TOKEN = /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,511}$/;
const encoder = new TextEncoder();

class AgentTranscriptError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
    this.name = "AgentTranscriptError";
  }
}

function fail(code, message) {
  throw new AgentTranscriptError(code, message);
}

function token(value) {
  return typeof value === "string" && TOKEN.test(value);
}

function cursor(value, epoch) {
  return (
    record(value) &&
    value.epoch === epoch &&
    Number.isSafeInteger(value.sequence) &&
    value.sequence >= 0
  );
}

function binding(value, expected) {
  if (
    !record(value) ||
    value.schemaVersion !== AGENT_TRANSCRIPT_SCHEMA_VERSION ||
    value.interactionSessionId !== expected.interactionSessionId ||
    value.agentId !== expected.agentId ||
    value.providerId !== expected.providerId ||
    !token(value.timelineEpoch) ||
    typeof value.historyComplete !== "boolean"
  ) {
    fail(
      "agent_transcript_response_invalid",
      "The transcript binding is invalid.",
    );
  }
  return {
    agentId: value.agentId,
    providerId: value.providerId,
    interactionSessionId: value.interactionSessionId,
    timelineEpoch: value.timelineEpoch,
    historyComplete: value.historyComplete,
  };
}

function sameBinding(left, right) {
  return (
    left.agentId === right.agentId &&
    left.providerId === right.providerId &&
    left.interactionSessionId === right.interactionSessionId &&
    left.timelineEpoch === right.timelineEpoch
  );
}

function entryId(epoch, sequence) {
  return `row:${epoch}:${sequence}`;
}

/** The running turn a page names, or null. */
function activeTurn(value) {
  if (value === null) return null;
  if (!record(value) || !isDureDomainIdV1(value.turnId) || !isDureDomainIdV1(value.clientMessageId)) {
    fail("agent_transcript_response_invalid", "The transcript's running turn is invalid.");
  }
  return { turnId: value.turnId, clientMessageId: value.clientMessageId };
}

/** Marks each person's message its agent holds without having taken it up
 * (`waitingPrompts`). `rows` are every row read, which end at the newest one,
 * and `turn` is the newest page's running turn. */
function markHeldPrompts(entries, rows, turn, epoch) {
  const waiting = waitingPrompts({ rows, activeTurn: turn });
  if (waiting.size === 0) return entries;
  const held = new Set(
    rows.flatMap(({ cursor, item }) =>
      item.body.type === "message" && item.body.role === "user" && waiting.has(item.clientMessageId)
        ? [entryId(epoch, cursor.sequence)]
        : [],
    ),
  );
  return entries.map((entry) => (held.has(entry.id) ? { ...entry, held: true } : entry));
}

/** `entries` without the prompts another entry stands for: those a
 * compaction's summary does (`summarizedPrompt`), and the messages of a cut
 * turn once a turn took their copy (`inputTakenAgain`), each of which prints
 * once, where it ran. `rows` are every row read. */
function withoutReplacedPrompts(entries, rows, epoch) {
  const summarized = summarizedPrompt(rows);
  const again = inputTakenAgain(rows);
  const prompts = new Set(
    rows.flatMap((row) => (summarized(row.item) || again.has(row) ? [entryId(epoch, row.cursor.sequence)] : [])),
  );
  return prompts.size === 0 ? entries : entries.filter((entry) => !prompts.has(entry.id));
}

function transcriptEntry(row, epoch) {
  if (
    !record(row) ||
    !cursor(row.cursor, epoch) ||
    !record(row.item) ||
    !isDureDomainIdV1(row.item.itemId) ||
    !Number.isSafeInteger(row.item.createdAtMs) ||
    row.item.createdAtMs < 0 ||
    !record(row.item.body) ||
    typeof row.item.body.type !== "string"
  ) {
    fail("agent_transcript_response_invalid", "A transcript row is invalid.");
  }
  const base = {
    id: entryId(epoch, row.cursor.sequence),
    createdAtMs: row.item.createdAtMs,
  };
  const body = row.item.body;
  switch (body.type) {
    case "message":
      if (
        (body.role !== "user" && body.role !== "assistant") ||
        typeof body.markdown !== "string"
      ) {
        fail("agent_transcript_response_invalid", "A message row is invalid.");
      }
      return { ...base, kind: "message", role: body.role, text: body.markdown };
    case "conversation_summary":
      return {
        ...base,
        kind: "message",
        role: "assistant",
        text: body.markdown,
        origin: {
          kind: "conversation_summary",
          ...(body.trigger === undefined ? {} : { trigger: body.trigger }),
          ...(body.command === undefined ? {} : { command: body.command }),
        },
      };
    case "goal_continuation": {
      const revision = body.goalRevision ?? body.goal_revision;
      if (typeof body.objective !== "string" || !Number.isSafeInteger(revision) || revision < 1) {
        fail("agent_transcript_response_invalid", "A goal continuation row is invalid.");
      }
      return { ...base, kind: "goal_continuation", text: body.objective };
    }
    case "pending_answer": {
      const request = body.request?.request;
      if (!record(request) || !["permission", "question"].includes(request.kind)) {
        fail("agent_transcript_response_invalid", "A confirmed answer row is invalid.");
      }
      const presentation = presentPendingAnswer(request, body.answer);
      const files = presentation.permission?.files;
      const text = [presentation.decision, presentation.reconnect && `Reconnect ${presentation.reconnect}`, presentation.permission?.title, presentation.permission?.description,
        files && permissionFilesText(files),
        ...presentation.questions.map(({ question, answer }) => `${question}\n${answer ?? "[hidden]"}`),
      ].filter(Boolean).join("\n\n");
      return { ...base, kind: "pending_answer", text };
    }
    case "reasoning":
      if (typeof body.text !== "string") {
        fail("agent_transcript_response_invalid", "A reasoning row is invalid.");
      }
      return { ...base, kind: "reasoning", text: body.text };
    case "tool": {
      const toolCallId = body.toolCallId ?? body.tool_call_id;
      if (
        !token(toolCallId) ||
        typeof body.name !== "string" ||
        !["running", "completed", "failed", "canceled"].includes(body.state)
      ) {
        fail("agent_transcript_response_invalid", "A tool row is invalid.");
      }
      return {
        ...base,
        kind: "tool",
        name: body.name,
        state: body.state,
        input: body.input,
        output: body.output,
      };
    }
    case "tool_input": {
      const jsonText = body.jsonText ?? body.json_text;
      if (typeof jsonText !== "string") {
        fail("agent_transcript_response_invalid", "A tool input row is invalid.");
      }
      return { ...base, kind: "tool_input", text: jsonText };
    }
    case "plan":
      return { ...base, kind: "plan", value: body.value };
    case "error":
      if (!token(body.code) || typeof body.message !== "string") {
        fail("agent_transcript_response_invalid", "An error row is invalid.");
      }
      return { ...base, kind: "error", code: body.code, text: body.message };
    case "history_boundary":
      if (typeof body.reason !== "string") {
        fail(
          "agent_transcript_response_invalid",
          "A history boundary row is invalid.",
        );
      }
      return { ...base, kind: "history_boundary", text: body.reason };
    case "lifecycle": {
      if (typeof body.state !== "string" || (body.detail != null && typeof body.detail !== "string")) {
        fail("agent_transcript_response_invalid", "A lifecycle row is invalid.");
      }
      // The chat goes on: only Dure's view of one cloud turn ended.
      const lost = cloudContactLost(body);
      if (lost) return { ...base, kind: "error", code: "cloud_client_lost", text: lost.reason };
      // Only a session that did not end cleanly says something to act on, as
      // in the desktop chat. Other state markers carry no conversation text.
      const reason = body.state === "session_exited" ? sessionExitReason(body.detail) : null;
      return reason === null ? null : { ...base, kind: "session_exited", text: reason };
    }
    // A queued input's own text reaches the timeline as a user message when
    // its turn is dispatched.
    case "queued_input":
    case "provider_evidence":
      return null;
    default:
      fail(
        "agent_transcript_response_invalid",
        `Unsupported transcript row type: ${body.type}`,
      );
  }
}

function liveEntry(value, completedItemIds) {
  if (
    !record(value) ||
    !isDureDomainIdV1(value.streamId) ||
    !isDureDomainIdV1(value.itemId) ||
    !["assistant", "reasoning", "tool_input"].includes(value.kind) ||
    typeof value.text !== "string" ||
    !Number.isSafeInteger(value.updatedAtMs) ||
    value.updatedAtMs < 0
  ) {
    fail(
      "agent_transcript_response_invalid",
      "A live transcript row is invalid.",
    );
  }
  if (completedItemIds.has(value.itemId)) return null;
  const base = {
    id: `live:${value.streamId}`,
    createdAtMs: value.updatedAtMs,
  };
  if (value.kind === "assistant") {
    return { ...base, kind: "message", role: "assistant", text: value.text };
  }
  return { ...base, kind: value.kind, text: value.text };
}

/** How a request that waits for a person is headed, by its kind. */
const PENDING_REQUESTS = new Map([
  ["permission", "Waiting for approval"],
  ["question", "Waiting for an answer"],
  ["unknown", "Waiting for an answer"],
]);

/** A request the agent waits on now. It is no row of the timeline until it is
 * answered (`pending_answer`). One this reader can't show, as from a newer
 * backend, still says that it waits, and the rest of the transcript stays. */
function pendingRequestEntry(pending, index) {
  const request = record(pending) && record(pending.request) ? pending.request : {};
  const kind = PENDING_REQUESTS.has(request.kind) ? request.kind : "unknown";
  return {
    id: `pending:${isDureDomainIdV1(request.requestId) ? request.requestId : `unreadable-${index}`}`,
    createdAtMs: Number.isSafeInteger(request.createdAtMs) && request.createdAtMs >= 0 ? request.createdAtMs : 0,
    kind: "pending_request",
    request: kind,
    text: kind !== "unknown" && record(request.payload)
      ? pendingRequestText(pendingPresentation(request))
      : "Dure could not display this request.",
  };
}

function parsePage(read, request, expectedBinding, expectedIdentity) {
  if (record(read) && read.type === "reset") {
    fail(
      "agent_transcript_timeline_reset",
      "The conversation timeline changed while the transcript was being read.",
    );
  }
  if (!record(read) || read.type !== "page" || !record(read.page)) {
    fail(
      "agent_transcript_response_invalid",
      "The transcript response is invalid.",
    );
  }
  const page = read.page;
  const parsedBinding = binding(page.binding, {
    ...expectedIdentity,
    interactionSessionId: request.interactionSessionId,
  });
  if (expectedBinding && !sameBinding(parsedBinding, expectedBinding)) {
    fail(
      "agent_transcript_authority_changed",
      "The conversation authority changed while the transcript was being read.",
    );
  }
  if (
    !Array.isArray(page.rows) ||
    page.rows.length > PAGE_ROWS ||
    !Array.isArray(page.liveText) ||
    !Array.isArray(page.pendingRequests) ||
    typeof page.hasMore !== "boolean" ||
    !cursor(page.finalCursor, parsedBinding.timelineEpoch)
  ) {
    fail(
      "agent_transcript_response_invalid",
      "The transcript page is invalid.",
    );
  }
  const sequences = page.rows.map((row) => {
    if (!record(row) || !cursor(row.cursor, parsedBinding.timelineEpoch)) {
      fail("agent_transcript_response_invalid", "A transcript cursor is invalid.");
    }
    return row.cursor.sequence;
  });
  if (
    sequences.some(
      (sequence, index) => index > 0 && sequence <= sequences[index - 1],
    ) ||
    (page.hasMore && sequences.length === 0)
  ) {
    fail(
      "agent_transcript_response_invalid",
      "The transcript page is not ordered.",
    );
  }
  if (request.direction === "tail") {
    if (
      request.cursor !== null ||
      (sequences.length > 0 &&
        sequences.at(-1) !== page.finalCursor.sequence)
    ) {
      fail(
        "agent_transcript_response_invalid",
        "The transcript tail window is invalid.",
      );
    }
  } else if (
    request.direction !== "before" ||
    !cursor(request.cursor, parsedBinding.timelineEpoch) ||
    sequences.some((sequence) => sequence >= request.cursor.sequence) ||
    (sequences.length > 0 && sequences[0] !== page.finalCursor.sequence)
  ) {
    fail(
      "agent_transcript_response_invalid",
      "The transcript history window is invalid.",
    );
  }
  const completedItemIds = new Set(
    page.rows.flatMap((row) =>
      record(row.item) && isDureDomainIdV1(row.item.itemId) ? [row.item.itemId] : [],
    ),
  );
  // A compaction's evidence reads as its summary (`readConversationSummary`).
  const rows = page.rows.map((row) =>
    record(row.item) ? { ...row, item: { ...row.item, body: readConversationSummary(bodyAsGiven(row.item.body)) } } : row,
  );
  const entries = rows
    .map((row) => transcriptEntry(row, parsedBinding.timelineEpoch))
    .filter((entry) => entry !== null);
  const liveEntries = page.liveText
    .map((value) => liveEntry(value, completedItemIds))
    .filter((entry) => entry !== null);
  return {
    binding: parsedBinding,
    rows,
    activeTurn: activeTurn(page.activeTurn),
    entries,
    // What the agent does now, then what it waits for.
    currentEntries: [...liveEntries, ...page.pendingRequests.map(pendingRequestEntry)],
    hasMore: page.hasMore,
    beforeCursor:
      sequences.length === 0
        ? null
        : { epoch: parsedBinding.timelineEpoch, sequence: sequences[0] },
  };
}

function validLimit(value) {
  return (
    value === null ||
    (Number.isSafeInteger(value) && value > 0 && value <= AGENT_TRANSCRIPT_MAX_ENTRIES)
  );
}

function transcriptResult(bindingValue, entries, entryLimit) {
  if (entries.length > AGENT_TRANSCRIPT_MAX_ENTRIES) {
    fail(
      "agent_transcript_entry_limit",
      `The transcript exceeds ${AGENT_TRANSCRIPT_MAX_ENTRIES} entries.`,
    );
  }
  return {
    schemaVersion: AGENT_TRANSCRIPT_SCHEMA_VERSION,
    kind: "dure.agent_transcript",
    binding: bindingValue,
    scope:
      entryLimit === null
        ? { kind: "all" }
        : { kind: "last", count: entryLimit },
    entries: entryLimit === null ? entries : entries.slice(-entryLimit),
  };
}

/** The providers whose native CLI transcript this module reads: the ones the
 * shared provider transcript reader (`dure-provider-transcript`) reads. */
const NATIVE_TRANSCRIPT_PROVIDERS = Object.freeze(["claude", "codex", "pi", "antigravity"]);

/** Whether `provider` keeps a native CLI transcript this module reads. */
function nativeTranscriptProvider(provider) {
  return NATIVE_TRANSCRIPT_PROVIDERS.includes(provider);
}

/** Resolves the one exact native provider record shared by pane copy and CLI. */
export function nativeAgentTranscriptSource(agent, runtimeBinding) {
  if (
    !record(agent) ||
    !isDureDomainIdV1(agent.id) ||
    !nativeTranscriptProvider(agent.provider)
  ) {
    return { kind: "unsupported" };
  }
  const bindingValue = runtimeBinding ?? agent.runtimeBinding;
  const local = bindingValue
    ? bindingValue.source === "local"
    : agent.sessionKind === "pty";
  if (!local) return { kind: "remote" };
  const identity = bindingValue?.conversationIdentity;
  const conversationId = bindingValue
    ? identity?.providerId === agent.provider
      ? identity.conversationId
      : undefined
    : agent.conversationId;
  if (!isDureDomainIdV1(conversationId)) {
    return { kind: "identity_unavailable" };
  }
  return {
    kind: "local",
    agentId: agent.id,
    provider: agent.provider,
    conversationId,
  };
}

/** The conversation an Agent records for its own provider: its binding's
 * projection when that names the Agent's provider, or, when its binding
 * records no conversation for any provider, the id the Agent recorded. A
 * projection for another provider means the Agent's recorded id may be that
 * provider's too, so there is none. */
export function recordedConversationId(agent) {
  if (!record(agent)) return undefined;
  const identity = agent.runtimeBinding?.conversationIdentity;
  const conversationId = identity
    ? identity.providerId === agent.provider
      ? identity.conversationId
      : undefined
    : agent.conversationId;
  return typeof conversationId === "string"
    ? conversationId.trim() || undefined
    : undefined;
}

/** The conversation an Agent last recorded, for reading after its session
 * ended: the exact record above, or else its recorded conversation
 * (`recordedConversationId`). A live session reads only its binding's
 * record, which this never replaces. */
export function recordedAgentTranscriptSource(agent) {
  const source = nativeAgentTranscriptSource(agent);
  const conversationId = recordedConversationId(agent);
  return source.kind === "identity_unavailable" && isDureDomainIdV1(conversationId)
    ? { kind: "local", agentId: agent.id, provider: agent.provider, conversationId }
    : source;
}

function count(value) {
  return Number.isSafeInteger(value) && value >= 0;
}

/** The well-formed image references of a provider transcript entry. The
 * field is additive and a backend may be newer than this client, so an
 * attachment of a kind it does not know, or a malformed one, is left out
 * rather than failing the read. */
function providerAttachments(value) {
  if (!Array.isArray(value)) return [];
  return value.flatMap((attachment) =>
    record(attachment) &&
    attachment.kind === "image" &&
    count(attachment.record) &&
    count(attachment.index) &&
    typeof attachment.mediaType === "string" &&
    count(attachment.byteSize) &&
    (attachment.pasteId === undefined || count(attachment.pasteId))
      ? [
          {
            kind: "image",
            record: attachment.record,
            index: attachment.index,
            mediaType: attachment.mediaType,
            byteSize: attachment.byteSize,
            // A size is kept only whole and named by the image's header.
            ...(count(attachment.width) &&
            count(attachment.height) &&
            attachment.width > 0 &&
            attachment.height > 0
              ? { width: attachment.width, height: attachment.height }
              : {}),
            ...(attachment.pasteId === undefined
              ? {}
              : { pasteId: attachment.pasteId }),
          },
        ]
      : [],
  );
}

/** What a transcript entry is when neither the person nor the agent said it,
 * by its origin's kind: how a printed transcript heads it (`heading`) and
 * what it prints above the text (`lead`), and the origin as this client keeps
 * it, or undefined when it is malformed (`read`). */
const ENTRY_ORIGINS = new Map([
  [
    "inbox_wake",
    {
      heading: () => "Inbox wake",
      read: ({ kind, reference, messages }) =>
        token(reference) && Number.isSafeInteger(messages) && messages > 0
          ? { kind, reference, messages }
          : undefined,
    },
  ],
  [
    "conversation_summary",
    {
      heading: ({ trigger, command }) =>
        `Conversation summary${
          command ? ` (${command.trim().split(/\s/u, 1)[0]})` : trigger === "auto" ? " (automatic)" : ""
        }`,
      lead: ({ command }) => commandWithInstructions(command),
      read: ({ kind, recordedAt, trigger, command }) => ({
        kind,
        ...(typeof recordedAt === "string" && Date.parse(recordedAt) > 0
          ? { recordedAt }
          : {}),
        ...(trigger === "manual" || trigger === "auto" ? { trigger } : {}),
        ...(typeof command === "string" && command ? { command } : {}),
      }),
    },
  ],
]);

/** The origin the reader names for an entry. The field is additive like the
 * attachments, so an origin this client does not know leaves the message as
 * it was. */
function providerEntryOrigin(value) {
  return record(value) ? ENTRY_ORIGINS.get(value.kind)?.read(value) : undefined;
}

/** Converts a provider-owned transcript into the shared model: a native CLI
 * transcript this module reads, or a page of a provider's history in the same
 * shape that the backend owning a Chat session read for it, as it does for a
 * provider that keeps no transcript file. */
export function agentTranscriptFromProvider({
  source,
  entryLimit,
  transcript,
}) {
  if (
    !record(source) ||
    source.kind !== "local" ||
    !isDureDomainIdV1(source.agentId) ||
    !isDureDomainIdV1(source.provider) ||
    !isDureDomainIdV1(source.conversationId) ||
    !validLimit(entryLimit) ||
    !record(transcript) ||
    transcript.schemaVersion !== AGENT_TRANSCRIPT_SCHEMA_VERSION ||
    transcript.provider !== source.provider ||
    transcript.conversationId !== source.conversationId ||
    typeof transcript.historyComplete !== "boolean" ||
    !Array.isArray(transcript.entries) ||
    transcript.entries.length > AGENT_TRANSCRIPT_MAX_ENTRIES
  ) {
    fail(
      "agent_transcript_response_invalid",
      "The provider transcript response is invalid.",
    );
  }
  const entries = transcript.entries.map((entry, index) => {
    if (
      !record(entry) ||
      !["user", "agent"].includes(entry.role) ||
      typeof entry.text !== "string"
    ) {
      fail(
        "agent_transcript_response_invalid",
        "A provider transcript entry is invalid.",
      );
    }
    const attachments = providerAttachments(entry.attachments);
    const origin = providerEntryOrigin(entry.origin);
    return {
      id: `provider:${index + 1}`,
      createdAtMs: index,
      kind: "message",
      role: entry.role === "user" ? "user" : "assistant",
      text: entry.text,
      ...(attachments.length > 0 ? { attachments } : {}),
      ...(origin ? { origin } : {}),
    };
  });
  return transcriptResult(
    {
      agentId: source.agentId,
      providerId: transcript.provider,
      interactionSessionId: transcript.conversationId,
      timelineEpoch: "provider-transcript-v1",
      historyComplete: transcript.historyComplete,
      source: {
        kind: "provider_transcript",
        conversationId: transcript.conversationId,
      },
    },
    entries,
    entryLimit,
  );
}

/**
 * Reads one canonical conversation timeline from newest to oldest. Selection
 * and serialization live here so browser clipboard and CLI stdout cannot
 * drift into different definitions of an entry or "whole conversation".
 */
export async function collectAgentTranscript({
  agentId,
  providerId,
  interactionSessionId,
  entryLimit,
  readPage,
}) {
  if (
    !isDureDomainIdV1(agentId) ||
    !isDureDomainIdV1(providerId) ||
    !isDureDomainIdV1(interactionSessionId) ||
    !validLimit(entryLimit) ||
    typeof readPage !== "function"
  ) {
    fail("agent_transcript_request_invalid", "The transcript request is invalid.");
  }

  let request = {
    schemaVersion: AGENT_TRANSCRIPT_SCHEMA_VERSION,
    interactionSessionId,
    direction: "tail",
    cursor: null,
    limit: PAGE_ROWS,
  };
  let transcriptBinding;
  let turn = null;
  let currentEntries = [];
  let entries = [];
  let rows = [];

  for (let pageNumber = 0; pageNumber < MAX_PAGES; pageNumber += 1) {
    const page = parsePage(await readPage(request), request, transcriptBinding, {
      agentId,
      providerId,
    });
    transcriptBinding ??= page.binding;
    if (request.direction === "tail") {
      currentEntries = page.currentEntries;
      turn = page.activeTurn;
    }
    rows = [...page.rows, ...rows];
    entries = withoutReplacedPrompts(
      [...page.entries, ...entries],
      rows,
      page.binding.timelineEpoch,
    );
    if (entryLimit === null && entries.length + currentEntries.length > AGENT_TRANSCRIPT_MAX_ENTRIES) {
      fail(
        "agent_transcript_entry_limit",
        `The transcript exceeds ${AGENT_TRANSCRIPT_MAX_ENTRIES} entries.`,
      );
    }
    const selectedCount = entries.length + currentEntries.length;
    if (!page.hasMore || (entryLimit !== null && selectedCount >= entryLimit)) {
      const selected = [
        ...markHeldPrompts(entries, rows, turn, transcriptBinding.timelineEpoch),
        ...currentEntries,
      ];
      return transcriptResult(
        { ...transcriptBinding, source: { kind: "canonical_timeline" } },
        selected,
        entryLimit,
      );
    }
    if (!page.beforeCursor) {
      fail(
        "agent_transcript_cursor_unavailable",
        "The next transcript cursor is unavailable.",
      );
    }
    request = {
      ...request,
      direction: "before",
      cursor: page.beforeCursor,
    };
  }
  fail(
    "agent_transcript_page_limit",
    `The transcript exceeds ${MAX_PAGES} pages.`,
  );
}

function indentedJson(value) {
  if (value === null || value === undefined) return "";
  let source;
  try {
    source = JSON.stringify(value, null, 2);
  } catch {
    fail(
      "agent_transcript_serialization_failed",
      "A transcript entry could not be serialized.",
    );
  }
  return source
    .split("\n")
    .map((line) => `    ${line}`)
    .join("\n");
}

/** Whose message it is: the assistant's, the person's, or what an entry
 * neither of them said is. */
function messageAuthor(entry) {
  return (
    ENTRY_ORIGINS.get(entry.origin?.kind)?.heading(entry.origin) ??
    (entry.role === "user" ? "User" : "Assistant")
  );
}

function formatMessageText(entry) {
  if (entry.role !== "user") return entry.text;
  const { body, attachments } = splitPromptAttachments(entry.text);
  if (attachments.length === 0) return body;
  const files = attachments.map(({ fileName }) => `    ${fileName}`).join("\n");
  return [body, `### Attached files\n\n${files}`].filter(Boolean).join("\n\n");
}

/** A historical exit has no live restart countdown. Keep the exact reason
 * as an indented code block, even when a provider's words contain backticks. */
function formatSessionExit(reason) {
  const copy = sessionExitCopy(reason);
  let sentence;
  if (copy) {
    sentence = sessionExitEnglish[copy];
  } else if (reason === "runtime_start_failed") {
    sentence = "This session couldn't start several times in a row.";
  } else {
    const restart = parkedLaunchReason(reason);
    if (!restart) return reason;
    sentence = restart.detail
      ? `${restart.provider} couldn't restart the session and reported “${restart.detail}”.`
      : `${restart.provider} couldn't restart the session.`;
  }
  return `${sentence}\n\n    ${reason.replaceAll("\n", "\n    ")}`;
}

function formatEntry(entry) {
  switch (entry.kind) {
    case "message":
      return [
        `## ${messageAuthor(entry)}${
          entry.held ? " (queued: the agent has not taken it up yet)" : ""
        }`,
        ENTRY_ORIGINS.get(entry.origin?.kind)?.lead?.(entry.origin),
        formatMessageText(entry),
      ]
        .filter((part) => part !== undefined)
        .join("\n\n");
    case "goal_continuation":
      return `## Goal continuation\n\n${entry.text}`;
    case "pending_answer":
      return `## Confirmed answer\n\n${entry.text}`;
    case "pending_request":
      return `## ${PENDING_REQUESTS.get(entry.request)} (a person answers it in the Dure app)\n\n${entry.text}`;
    case "reasoning":
      return `## Reasoning\n\n${entry.text}`;
    case "tool": {
      const sections = [`## Tool · ${entry.name} (${entry.state})`];
      const input = indentedJson(entry.input);
      const output = indentedJson(entry.output);
      if (input) sections.push(`### Input\n\n${input}`);
      if (output) sections.push(`### Output\n\n${output}`);
      return sections.join("\n\n");
    }
    case "tool_input":
      return `## Tool input\n\n${entry.text}`;
    case "plan": {
      const value = indentedJson(entry.value);
      return `## Plan${value ? `\n\n${value}` : ""}`;
    }
    case "error":
      return `## Error · ${entry.code}\n\n${entry.text}`;
    case "history_boundary":
      return `## History boundary\n\n> ${entry.text.replaceAll("\n", "\n> ")}`;
    case "session_exited":
      return `## Session ended\n\n${formatSessionExit(entry.text)}`;
    default:
      fail(
        "agent_transcript_serialization_failed",
        "A transcript entry has an unsupported kind.",
      );
  }
}

export function formatAgentTranscript(transcript, { json = false } = {}) {
  if (
    !record(transcript) ||
    transcript.schemaVersion !== AGENT_TRANSCRIPT_SCHEMA_VERSION ||
    transcript.kind !== "dure.agent_transcript" ||
    !record(transcript.binding) ||
    !Array.isArray(transcript.entries)
  ) {
    fail(
      "agent_transcript_serialization_failed",
      "The transcript result is invalid.",
    );
  }
  let output;
  if (json) {
    try {
      output = `${JSON.stringify(transcript, null, 2)}\n`;
    } catch {
      fail(
        "agent_transcript_serialization_failed",
        "The transcript could not be serialized.",
      );
    }
  } else {
    const history = transcript.binding.historyComplete
      ? "complete"
      : "available canonical history only (provider history is incomplete)";
    const sourceIdentity =
      transcript.binding.source?.kind === "provider_transcript"
        ? `- Provider conversation: \`${transcript.binding.source.conversationId}\``
        : `- Interaction session: \`${transcript.binding.interactionSessionId}\``;
    const header = [
      "# Dure agent transcript",
      "",
      `- Agent: \`${transcript.binding.agentId}\``,
      `- Provider: \`${transcript.binding.providerId}\``,
      sourceIdentity,
      `- History: ${history}`,
    ].join("\n");
    const body = transcript.entries.length
      ? transcript.entries.map(formatEntry).join("\n\n---\n\n")
      : "_No transcript entries._";
    output = `${header}\n\n${body}\n`;
  }
  if (encoder.encode(output).byteLength > MAX_OUTPUT_BYTES) {
    fail(
      "agent_transcript_output_limit",
      `The formatted transcript exceeds ${MAX_OUTPUT_BYTES} bytes.`,
    );
  }
  return output;
}
