/**
 * Verifiable single-message quotes of a person's words (#5695).
 *
 * A sender who can read a conversation mints an unguessable quote ID (`quo-...`)
 * through `team.personal_command` (`do: "quote"`). A receiver resolves it
 * through `team.personal_query` (`read: "quote"`) to verify person authorship,
 * timestamp, exact text, minimal provenance, and any settled question without
 * gaining access to the rest of that conversation.
 */

import { hostname } from "node:os";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { decided, personsConversation, sendPersonalWorkspace } from "./personal-workspace.mjs";
import { TEAM_CAPABILITY } from "./workspace-features.mjs";

const MAX_QUOTES_PER_SEND = 5;

const POSITIVE_SEQ = /^[1-9][0-9]{0,18}$/u;
const RESOURCE_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/u;
const QUOTE_ID = /^quo-[A-Za-z0-9._:-]{1,124}$/u;

export function isQuoteId(value) {
  return typeof value === "string" && QUOTE_ID.test(value);
}

/** Parses one `<message-ref>` for `--quote` or `dure quote create`:
 * - `<seq>`: positive message number in the calling agent's Work DM
 * - `<conversation>:<seq>`: explicit conversation ID and message number
 * - `quo-...`: an existing verifiable quote ID */
export function parseQuoteReference(raw) {
  const value = typeof raw === "string" ? raw.trim() : "";
  if (!value || value.startsWith("-")) {
    throw quoteError("quote_ref_invalid", "Give a message number (e.g. 12), <conversation>:<seq>, or a quote ID (quo-...).");
  }
  if (isQuoteId(value)) return { kind: "quote_id", id: value };
  if (POSITIVE_SEQ.test(value)) {
    const seq = Number(value);
    if (Number.isSafeInteger(seq) && seq >= 1) return { kind: "seq", seq };
  }
  const split = value.lastIndexOf(":");
  if (split > 0) {
    const conversation = value.slice(0, split);
    const seqText = value.slice(split + 1);
    if (RESOURCE_ID.test(conversation) && POSITIVE_SEQ.test(seqText)) {
      const seq = Number(seqText);
      if (Number.isSafeInteger(seq) && seq >= 1) {
        return { kind: "conversation_seq", conversation, seq };
      }
    }
  }
  throw quoteError(
    "quote_ref_invalid",
    `Invalid quote reference '${value}': use a message number (e.g. 12), <conversation>:<seq>, or a quote ID (quo-...).`,
  );
}

/** Extracts repeatable `--quote <message-ref>` flags before `--` from `args`. */
export function extractQuotes(args) {
  const remaining = [];
  const quotes = [];
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    if (argument !== "--quote") {
      remaining.push(argument);
      continue;
    }
    const value = args[++index];
    if (!value || value.startsWith("-")) {
      throw new Error("--quote requires a message number (e.g. 12), <conversation>:<seq>, or a quote ID (quo-...).");
    }
    if (quotes.length >= MAX_QUOTES_PER_SEND) {
      throw new Error(`At most ${MAX_QUOTES_PER_SEND} --quote references may be attached to one message.`);
    }
    quotes.push(value);
  }
  return { quotes, remaining };
}

function quoteError(code, message) {
  return Object.assign(new Error(message), { code });
}

const INVALID_QUOTE_REASONS = Object.freeze({
  deleted: "The quoted message was deleted by its author.",
  empty: "That message has no text to quote.",
  not_a_person: "Only a person's message or an answered question can be quoted.",
  not_answered: "That question has not been answered by a person yet.",
  not_answered_directly: "That question was not answered directly by the person.",
  question_changed: "The question that message answered was reopened or changed after the person replied.",
  question_deleted: "The question that message answered was deleted, so its answer can no longer be verified.",
  secret: "Secret prompts and their responses cannot be quoted.",
  unverified_origin: "Dure can't tell that the person wrote this message, so it can't be quoted. Ask them in Work.",
});

function formatRefusalWhy(why) {
  if (why === undefined || why === null || why === "") return "";
  if (typeof why === "string" || typeof why === "number" || typeof why === "boolean") return String(why);
  try {
    return JSON.stringify(why);
  } catch {
    return "";
  }
}

/** Human-readable explanation for a workspace refusal during quote create/resolve. */
function quoteRefusalMessage(refused) {
  const code = refused?.code;
  const why = refused?.why;
  if (code === "unknown_quote") return "No verifiable quote with that ID was found on this backend.";
  if (code === "invalid_quote") {
    return INVALID_QUOTE_REASONS[why] ?? `Cannot verify or quote that message (${formatRefusalWhy(why) || "invalid"}).`;
  }
  if (code === "unknown_message") return "No message with that number exists in that conversation.";
  if (code === "unknown_conversation") return "No conversation with that ID was found.";
  if (code === "denied") return "You do not have permission to read that conversation.";
  if (code === "feature_missing" || code === "unsupported") {
    return "This host's Dure backend does not support verifiable quotes yet; update Dure on this host.";
  }
  if (code === "frozen") return "This workspace is frozen, so new quote references cannot be created.";
  if (code === "not_registered") return "This agent has no Work conversation on this backend yet.";
  if (code === "limited") return "Too many quote requests just now; try again shortly.";
  const detail = formatRefusalWhy(why);
  return `Dure refused the quote request (${code ?? "refused"}${detail ? `: ${detail}` : ""}).`;
}

function isRemoteBackend(backend) {
  const kind = backend?.profile?.transport?.kind;
  return Boolean(kind && kind !== "local");
}

function checkWorkspaceCapability(backend) {
  if (backend?.error) throw backend.error;
  if (!backend?.profile) {
    throw quoteError("quote_backend_unavailable", "No Dure backend profile is available for verifiable quotes.");
  }
  const caps = backend.profile.expected?.capabilities;
  if (Array.isArray(caps) && !caps.includes(TEAM_CAPABILITY)) {
    throw quoteError(
      "quote_unsupported",
      "This host's Dure backend does not support verifiable quotes yet; update Dure on this host.",
    );
  }
}

function translateTransportError(error) {
  const remote = backendRefusalCode(error);
  if (remote === "backend_expectation_mismatch" || remote === "backend_operation_unsupported" || remote === "team_operation_unknown") {
    return quoteError(
      "quote_unsupported",
      "This host's Dure backend does not support verifiable quotes yet; update Dure on this host.",
    );
  }
  if (remote === "team_agent_unknown") {
    return quoteError("quote_agent_unknown", "This backend does not recognize the calling agent for its personal workspace.");
  }
  if (remote === "team_not_hosted") {
    return quoteError("quote_not_hosted", "This backend does not host a personal workspace right now.");
  }
  return error;
}

function recordOnOf(backend, computerName) {
  if (isRemoteBackend(backend)) {
    const profile = backend.profile.id;
    const host = backend.profile.transport?.host;
    return {
      kind: "remote",
      profile,
      ...(host && host !== profile ? { host } : {}),
    };
  }
  const computer = (typeof computerName === "string" ? computerName.trim() : "") || hostname() || "this computer";
  return { kind: "local", computer };
}

function formatRecordOn(recordOn) {
  if (!recordOn) {
    return formatRecordOn(recordOnOf(null));
  }
  if (recordOn.kind === "remote") {
    const host = recordOn.host && recordOn.host !== recordOn.profile ? `, ${recordOn.host}` : "";
    return `record on server ${recordOn.profile}${host}`;
  }
  const name = recordOn.computer;
  return name && name !== "this computer" ? `record on this computer (${name})` : "record on this computer";
}

/** Resolves one verifiable quote ID (`quo-...`) against `backend`. */
export async function resolveQuote({
  id,
  backend,
  requestBackend = performBackendProfileRequest,
  environment = process.env,
  computerName,
}) {
  const trimmed = typeof id === "string" ? id.trim() : "";
  if (!isQuoteId(trimmed)) {
    throw quoteError("quote_id_invalid", "Give a quote ID beginning with quo-.");
  }
  checkWorkspaceCapability(backend);
  // A local agent identity means nothing on another host's personal workspace;
  // omit it over SSH so the remote backend runs the read cleanly (#5695).
  const sender = isRemoteBackend(backend) ? null : callerClaim(environment);
  let raw;
  try {
    raw = await sendPersonalWorkspace({
      backend,
      requestBackend,
      operation: "team.personal_query",
      field: "query",
      value: { read: "quote", id: trimmed },
      sender,
    });
  } catch (error) {
    throw translateTransportError(error);
  }
  const outcome = decided(raw);
  if (outcome.refused) {
    throw quoteError(`quote_${outcome.refused.code}`, quoteRefusalMessage(outcome.refused));
  }
  const quote = outcome.done;
  if (
    !quote ||
    typeof quote !== "object" ||
    !isQuoteId(quote.id) ||
    typeof quote.body !== "string" ||
    !quote.author ||
    typeof quote.author !== "object"
  ) {
    throw quoteError("quote_response_invalid", "The backend returned an invalid quote response.");
  }
  return { quote, recordOn: recordOnOf(backend, computerName) };
}

/** Mints (or validates an existing) verifiable quote reference on `backend`. */
export async function createQuote({
  ref,
  backend,
  requestBackend = performBackendProfileRequest,
  environment = process.env,
}) {
  const parsed = typeof ref === "string" ? parseQuoteReference(ref) : ref;
  if (parsed.kind === "quote_id") {
    const { quote } = await resolveQuote({ id: parsed.id, backend, requestBackend, environment });
    return { id: quote.id, created: false, quote };
  }
  checkWorkspaceCapability(backend);
  const remote = isRemoteBackend(backend);
  const sender = remote ? null : callerClaim(environment);
  const send = async (operation, field, value) => {
    try {
      return await sendPersonalWorkspace({
        backend, requestBackend, operation, field, value, sender,
      });
    } catch (error) {
      throw translateTransportError(error);
    }
  };
  let conversation;
  if (parsed.kind === "seq") {
    if (!sender) {
      throw quoteError(
        "quote_conversation_required",
        remote
          ? "On another backend, pass <conversation>:<seq> instead of a bare message number."
          : "Outside an agent session, pass <conversation>:<seq> instead of a bare message number.",
      );
    }
    const found = await personsConversation(send);
    if (found.refused) {
      throw quoteError(`quote_${found.refused.code}`, quoteRefusalMessage(found.refused));
    }
    if (!found.conversation) {
      throw quoteError(
        "quote_unknown_message",
        `There is no message ${parsed.seq} in your Work conversation with the person.`,
      );
    }
    conversation = found.conversation;
  } else {
    conversation = parsed.conversation;
  }
  const created = decided(await send("team.personal_command", "command", {
    do: "quote",
    conversation,
    seq: parsed.seq,
  }));
  if (created.refused) {
    throw quoteError(`quote_${created.refused.code}`, quoteRefusalMessage(created.refused));
  }
  const id = created.done?.id;
  if (!isQuoteId(id)) {
    throw quoteError("quote_response_invalid", "The backend did not return a valid quote ID.");
  }
  return { id, created: true };
}

/** Validates and mints all `--quote` references attached to one `dure send`.
 * Returns unique quote IDs in order. Throws before anything is sent if any
 * reference is invalid, unreachable, or refused. */
export async function prepareSendQuotes({
  refs,
  backend,
  remote = false,
  requestBackend = performBackendProfileRequest,
  environment = process.env,
}) {
  if (!refs?.length) return [];
  const parsed = refs.map((ref) => parseQuoteReference(ref));
  if (remote) {
    const bare = parsed.find((item) => item.kind === "seq");
    if (bare) {
      const profileId = backend?.profile?.id ?? "that remote backend";
      throw quoteError(
        "quote_remote_unreachable",
        `--quote ${bare.seq} refers to your Work conversation on this computer, which an agent on ${profileId} cannot reach to verify. ` +
          `Pass a quote ID or <conversation>:<seq> hosted on ${profileId}, or omit --quote. Nothing was sent.`,
      );
    }
  }
  const ids = [];
  const seen = new Set();
  for (const item of parsed) {
    const { id } = await createQuote({ ref: item, backend, requestBackend, environment });
    if (!seen.has(id)) {
      seen.add(id);
      ids.push(id);
    }
  }
  return ids;
}

/** Footer text appended to a `dure send` message naming each quote reference
 * so the receiver knows how to verify it at source before acting. */
export function formatQuoteLines(ids, { crossBackend = false } = {}) {
  if (!ids?.length) return "";
  const command = (id) => crossBackend
    ? `\`dure quote ${id} --backend <profile>\``
    : `\`dure quote ${id}\``;
  if (ids.length === 1) {
    return `Quote (verify at source before acting): ${command(ids[0])}`;
  }
  return `Quotes (verify at source before acting):\n${ids.map((id) => `- ${command(id)}`).join("\n")}`;
}

function quoteLines(text) {
  return String(text ?? "").split(/\r?\n/u).map((line) => (line ? `> ${line}` : ">")).join("\n");
}

function formatTime(ms) {
  return Number.isFinite(ms) ? new Date(ms).toISOString() : "unknown";
}

function formatOrigin(origin) {
  if (origin === "app") return "via Dure app";
  if (origin === "phone") return "via paired phone";
  return null;
}

function formatAuthor(author, orgKind) {
  const origin = formatOrigin(author.origin);
  if (author.displayName || author.handle) {
    const handle = author.handle ? `@${author.handle}` : null;
    const name = author.displayName ?? handle;
    const details = [
      handle && handle !== name ? handle : null,
      author.role ? author.role.replace(/^organization\./u, "") : null,
      author.kind || "person",
      origin,
      author.signed ? "signed" : null,
      author.standing === "removed" ? "former member" : null,
    ].filter(Boolean);
    return `${name} (${details.join(", ")})`;
  }
  const scope = orgKind === "personal" ? "workspace owner" : author.principal;
  const details = [scope, origin].filter(Boolean);
  return `${author.kind || "person"} (${details.join(", ")})`;
}

function formatPlace(place) {
  if (!place) return "unknown";
  let base;
  if (place.conversationKind === "channel") {
    const prefix = place.organizationKind === "team" ? "team channel" : "channel";
    base = place.channelName ? `${prefix} #${place.channelName}` : `private ${prefix}`;
  } else {
    const agent = place.withAgentName ?? place.withAgent;
    base = agent
      ? `direct conversation with ${agent}`
      : place.organizationKind === "team"
        ? "team direct conversation"
        : "direct conversation";
  }
  const notes = [
    place.inThread ? "in a thread" : null,
    place.isReply ? "reply to an earlier message" : null,
  ].filter(Boolean);
  return notes.length ? `${base} (${notes.join(", ")})` : base;
}

function formatQuestionSelection(question) {
  const response = question.response;
  const answer = question.answer;
  const lines = [];
  if (response?.kind === "select" && Array.isArray(response.options)) {
    lines.push(`Options: ${response.options.map((opt) => opt.label).join(" | ")}`);
    if (answer?.kind === "select" && Array.isArray(answer.optionIds)) {
      const byId = new Map(response.options.map((opt) => [opt.id, opt.label]));
      const chosen = answer.optionIds.map((id) => byId.get(id) ?? id);
      lines.push(`Selected: ${chosen.join(", ")}`);
    }
  } else if (response?.kind === "fields" && Array.isArray(response.fields)) {
    lines.push(`Fields: ${response.fields.map((field) => field.label).join(", ")}`);
  }
  return lines;
}

/** Formats a resolved quote for stdout (human-readable text or JSON). */
export function formatResolvedQuote(quote, { json = false, recordOn } = {}) {
  const resolvedRecordOn = recordOn ?? recordOnOf(null);
  if (json) {
    return `${JSON.stringify({ schemaVersion: 1, kind: "dure.quote", recordOn: resolvedRecordOn, quote })}\n`;
  }
  const lines = [
    `Verified quote ${quote.id} (${formatRecordOn(resolvedRecordOn)})`,
    `Author: ${formatAuthor(quote.author, quote.place?.organizationKind)}`,
    `Time: ${formatTime(quote.createdAtMs)}`,
  ];
  if (quote.editedAtMs !== undefined && quote.editedAtMs !== null) {
    lines.push(`Edited: ${formatTime(quote.editedAtMs)}`);
  }
  lines.push(`Place: ${formatPlace(quote.place)}`);
  if (quote.question) {
    const q = quote.question;
    const label = q.permission ? "Answered permission question" : "Answered question";
    const asker = q.askedByAgentName ?? q.askedByAgent ?? q.askedBy;
    lines.push(`${label} (asked by ${asker} at ${formatTime(q.askedAtMs)}):`);
    lines.push(quoteLines(q.body));
    lines.push(...formatQuestionSelection(q));
    lines.push("", "Answer:", quoteLines(quote.body));
  } else {
    lines.push("", quoteLines(quote.body));
  }
  lines.push(
    "",
    quote.question?.permission
      ? "Scope: Answered permission question — counts only for what it asked at that time, also when another agent carries it out; not approval for anything wider."
      : "Scope: Shows the person's words, when they said them, and to whom — not approval for money, limits, credentials, or wider permissions.",
  );
  return `${lines.join("\n")}\n`;
}

/** Formats a newly minted quote reference for stdout. */
export function formatCreatedQuote(id, { json = false, backendId } = {}) {
  if (json) {
    return `${JSON.stringify({ schemaVersion: 1, kind: "dure.quote.created", id })}\n`;
  }
  const backendFlag = backendId ? ` --backend ${backendId}` : "";
  return `${id}\nVerify: dure quote ${id}${backendFlag}\n`;
}
