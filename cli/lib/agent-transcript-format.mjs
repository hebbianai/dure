import {
  cloudContactLostEnglish,
  parkedLaunchReason,
  sessionExitCopy,
  sessionExitEnglish,
} from "./contracts/agent-session-exit.mjs";
import { commandWithInstructions } from "./contracts/conversation-summary.mjs";
import { splitPromptAttachments } from "./contracts/prompt-attachments.mjs";
import {
  isDureBackendProfileIdV1,
  isDureDomainIdV1,
} from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { cloudStartRefused } from "./cloud-steps.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";

export const AGENT_TRANSCRIPT_SCHEMA_VERSION = 1;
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

export function fail(code, message) {
  throw new AgentTranscriptError(code, message);
}

export function token(value) {
  return typeof value === "string" && TOKEN.test(value);
}

/** How a request that waits for a person is headed, by its kind. */
export const PENDING_REQUESTS = new Map([
  ["permission", "Waiting for approval"],
  ["question", "Waiting for an answer"],
  ["unknown", "Waiting for an answer"],
]);

/** What a transcript entry is when neither the person nor the agent said it,
 * by its origin's kind: how a printed transcript heads it (`heading`) and
 * what it prints above the text (`lead`), and the origin as this client keeps
 * it, or undefined when it is malformed (`read`). */
export const ENTRY_ORIGINS = new Map([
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

function indentedBlock(text) {
  return `    ${text.replaceAll("\n", "\n    ")}`;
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
  return `${sentence}\n\n${indentedBlock(reason)}`;
}

/** A lost local client for a Codex Cloud turn is not proof that the cloud turn
 * failed. State Dure's follow-up status and tell a reader what to check before
 * starting another agent. */
function formatCloudContactLost(entry, agentId, backendId) {
  const target = isDureDomainIdV1(agentId)
    ? [
        agentId,
        ...(isDureBackendProfileIdV1(backendId) && backendId !== "local"
          ? ["--backend", backendId]
          : []),
      ]
    : [];
  const wait = `\`${dureCommandLine(["wait", ...target])}\``;
  const show = `\`${dureCommandLine(["runs", "show", ...target])}\``;
  let heading = "## Cloud contact lost (turn may still be running)";
  let next;
  if (entry.lostAnswer === "arrived") {
    heading = "## Cloud contact lost";
    next = cloudContactLostEnglish.answered;
  } else if (entry.followed && !entry.lostAnswer) {
    next =
      `${cloudContactLostEnglish.followed} ` +
      `Only Dure's connection to the turn ended; check ${wait}, ${show}, or the thread in Codex before starting another agent.`;
  } else if (entry.resumable) {
    next =
      `${cloudContactLostEnglish.check} ` +
      `Only Dure's connection to the turn ended; check ${show} before starting another agent.`;
  } else {
    next =
      `${cloudContactLostEnglish.startNew} ` +
      `Only Dure's connection to the turn ended; check ${show} and Codex first to be sure the turn is no longer running.`;
  }
  const parts = [heading, cloudContactLostEnglish.said];
  if (typeof entry.cause === "string" && entry.cause.trim()) {
    parts.push(indentedBlock(entry.cause));
  }
  parts.push(next);
  return parts.join("\n\n");
}

function formatEntry(entry, agentId, backendId) {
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
    case "cloud_contact_lost":
      return formatCloudContactLost(entry, agentId, backendId);
    case "error":
      return `## Error · ${entry.code}\n\n${entry.code === "cloud_start_refused" ? cloudStartRefused(entry.text) : entry.text}`;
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

export function formatAgentTranscript(transcript, { json = false, backendId } = {}) {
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
      ? transcript.entries
          .map((entry) => formatEntry(entry, transcript.binding.agentId, backendId))
          .join("\n\n---\n\n")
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
