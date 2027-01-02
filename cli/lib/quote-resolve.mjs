/**
 * Shared read-only verifier for single-message quotes (#5695).
 *
 * Kept separate from `cli/lib/quote.mjs` (CLI send/create/formatting) so the
 * SSH orchestration delivery bundle carries only what `quote_resolve` needs.
 */

import { hostname } from "node:os";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { decided, sendPersonalWorkspace } from "./personal-workspace.mjs";
import { TEAM_CAPABILITY } from "./workspace-features.mjs";

const QUOTE_ID = /^quo-[A-Za-z0-9._:-]{1,124}$/u;

export function isQuoteId(value) {
  return typeof value === "string" && QUOTE_ID.test(value);
}

export function quoteError(code, message) {
  return Object.assign(new Error(message), { code });
}

const INVALID_QUOTE_REASONS = Object.freeze({
  deleted: "The quoted message was deleted by its author.",
  empty: "That message has no text to quote.",
  not_a_person: "Only a person's message or an answered question can be quoted.",
  not_answered: "That question is not answered by a person as it stands.",
  not_answered_directly: "That question was not answered directly by the person.",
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
export function quoteRefusalMessage(refused) {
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

export function isRemoteBackend(backend) {
  const kind = backend?.profile?.transport?.kind;
  return Boolean(kind && kind !== "local");
}

export function checkWorkspaceCapability(backend) {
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

export function translateTransportError(error) {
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

export function recordOnOf(backend, computerName) {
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
