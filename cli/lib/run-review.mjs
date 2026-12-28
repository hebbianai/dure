import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported, backendRequestFailure, CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { resolveRunAgent } from "./run-agent-selection.mjs";

const capability = "agent_runtime.pr_review.v1";
const update = "This Dure backend can't ask another agent yet. Update it.";
export const REVIEW_USAGE = `  dure runs review AGENT NUMBER --reader READER [--backend ID] [--json]
  dure runs answer ID yes [--backend ID] [--json]
  dure runs answer ID not-yet "REASON" [--backend ID] [--json]`;
export const REVIEW_HELP = `Review succeeds only for the approved commit and base branch. While waiting, use --reader to change readers.
Only the named reader can answer or change its answer from its own local Chat or terminal.
For a reason starting with "-", use -- as in dure runs answer ID not-yet -- "-missing file".
This helps agents that follow the rules, but an agent with your GitHub login can merge outside Dure.`;

export function invalidReviewOptions(action, values) {
  if (action !== "review" && action !== "answer") return values.reader !== undefined;
  return Object.keys(values).some(key => key !== "backend" && key !== "json" && !(key === "reader" && action === "review"));
}

export async function collectReview({ opts, resolveBackend, requestBackend, loadRegistry, failure, base }) {
  const [action, first, second, reason] = opts.rest;
  const ask = action === "review";
  const invalid = () => failure({ code: "runs_request_invalid", message: REVIEW_USAGE });
  const positive = /^[1-9]\d*$/;
  if (ask ? opts.rest.length !== 3 || !first || !opts.reader || !positive.test(second) || !Number.isSafeInteger(Number(second))
    : !positive.test(first) || !(second === "yes" && opts.rest.length === 3 ||
      second === "not-yet" && opts.rest.length === 4 && reason.trim())) return invalid();

  let backend;
  try {
    backend = await resolveBackend();
    if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
    const unsupported = backendCapabilityUnsupported(backend, capability, "ask another agent");
    if (unsupported) return failure({ ...unsupported, message: update });
    if (!ask && backend.profile.transport?.kind !== "local") return failure({
      code: "runs_request_invalid", message: "Answer from the reader's own Chat or terminal on this computer.",
    });
    let body = { schemaVersion: 1, id: first, answer: second, ...(reason && { reason }) };
    if (ask) {
      const registry = loadRegistry();
      const select = (selector, reader = false) => resolveRunAgent({ selector, registry, backend, requestBackend, strict: true,
        retry: id => ["runs", action, reader ? first : id, second, "--reader", reader ? id : opts.reader, "--backend", backend.profile.id] });
      const author = await select(first);
      if (author.error) return failure(author.error);
      const reader = await select(opts.reader, true);
      if (reader.error) return failure(reader.error);
      body = { schemaVersion: 1, number: Number(second), agentId: (author.run ?? author.agent).agentId,
        readerId: (reader.run ?? reader.agent).agentId,
        ...(backend.profile.transport?.kind === "local" && !backend.profile.default && { backend: backend.profile.id }) };
    }
    const response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: `agent_runtime.pr_review.${action}`, requiredCapabilities: [capability], body,
    }, { ...backend.transportOptions, deadlineMs: 30000 });
    const result = response?.result;
    const malformed = () => failure({ code: "runs_response_invalid", message: "Dure could not read the review." });
    const words = value => typeof value === "string" && value.trim() !== "";
    const commit = value => words(value) && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(value) && !/^0+$/.test(value);
    if (result?.schemaVersion !== 1) return malformed();
    if (result.state === "refused") return words(result.message)
      ? failure({ code: "runs_request_invalid", message: result.message }) : malformed();
    if (!commit(result.head) || !words(result.reader) || !words(result.id) || !positive.test(result.id) ||
        !Number.isSafeInteger(result.number) || result.number < 1 ||
        (result.previous != null && !commit(result.previous)) ||
        (result.proof != null && (result.state !== "yes" || result.proof.first !== result.previous ||
          !["first", "second", "remoteBase", "tree"].every(key => commit(result.proof[key])))) ||
        (result.retried !== undefined && typeof result.retried !== "boolean") ||
        (result.state === "not-yet" ? !words(result.reason) : result.reason != null) ||
        (ask ? result.number !== body.number || !["waiting", "yes", "not-yet"].includes(result.state)
          : result.id !== first || result.state !== second || (second === "not-yet" && result.reason !== reason))) return malformed();
    return { ...base, ok: !ask || result.state === "yes", review: result };
  } catch (error) {
    const problem = backendRequestFailure(error, backend?.profile);
    return failure(CAPABILITY_MISSING.has(error?.code) ? { ...problem, message: update } : problem);
  }
}

export function formatReview({ review, error }) {
  if (error) return error.message ?? "Dure could not read the review.";
  const { number, head, reader, state, previous, reason } = review;
  if (state === "yes") return head;
  if (state === "not-yet") return `Not yet from ${reader}: ${reason}`;
  if (review.retried) return `${reader} may have missed the question for PR #${number}. Dure is asking again. You can choose another reader.`;
  if (previous) return `${reader}'s yes was for ${previous.slice(0, 7)}. PR #${number} now waits for its yes on ${head.slice(0, 7)}.`;
  return `PR #${number} waits for ${reader}'s yes on ${head.slice(0, 7)}. Don't merge yet.`;
}
