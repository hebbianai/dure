// What a running OpenCode process is doing, folded from its plugin events.
// Kept apart from the plugin file because OpenCode calls every function that
// file exports as a plugin.
import { httpStatusReason, managedStateReport } from "./managed-hook-report.mjs";

const ownerVariable = "DURE_OPENCODE_REPORTER_PID";

/**
 * Whether this process is the one that reports for its terminal. The launch
 * configuration is inherited by everything OpenCode starts, so an OpenCode run
 * from one of its tools would otherwise move the state of the pane it runs in.
 */
export function claimOpenCodeReporter(environment, pid) {
  const owner = environment[ownerVariable];
  if (owner && owner !== String(pid)) return false;
  environment[ownerVariable] = String(pid);
  return true;
}

export function createOpenCodeActivity() {
  return {
    busy: new Set(), children: new Set(), pending: new Map(), failed: false, failure: undefined, aborted: false,
    reported: undefined,
  };
}

// Classes that say the plan or credit is used up: OpenAI's, ChatGPT's,
// Anthropic's and those of OpenCode's own plans (its RateLimitError passes).
const USED_UP = new Set(["insufficient_quota", "usage_limit_reached", "billing_error",
  "FreeUsageLimitError", "GoUsageLimitError", "BlackUsageLimitError"]);

// A retry status can quote the same refusal. Only a terminal APIError
// carries the provider response, and only its structured class refines a 429.
function apiErrorReason(data) {
  const reason = httpStatusReason(data?.statusCode);
  if (reason !== "rate_limit" || typeof data.responseBody !== "string") return reason;
  try {
    const error = JSON.parse(data.responseBody)?.error;
    if (USED_UP.has(error?.code) || USED_UP.has(error?.type)) return "usage_limit";
  } catch {
    // A gateway may return plain text or HTML. Keep the HTTP reason.
  }
  return reason;
}

/** Folds one event. Returns whether it finished the agent's last open turn. */
export function applyOpenCodeEvent(state, event) {
  const properties = event?.properties ?? {};
  const sessionId = properties.sessionID ?? properties.info?.id;
  const child = state.children.has(sessionId);
  switch (event?.type) {
    case "session.created":
    case "session.updated":
      if (properties.info?.parentID) state.children.add(properties.info.id);
      return false;
    case "session.deleted":
      state.busy.delete(sessionId);
      state.children.delete(sessionId);
      for (const [id, request] of state.pending) if (request.sessionId === sessionId) state.pending.delete(id);
      return false;
    case "session.status": {
      // A subagent runs inside its parent's turn, which stays busy for it.
      if (child || !sessionId) return false;
      if (properties.status?.type !== "idle") {
        state.busy.add(sessionId);
        state.failed = false;
        state.failure = undefined;
        state.aborted = false;
        return false;
      }
      // OpenCode repeats idle; only the transition ends a turn.
      if (!state.busy.delete(sessionId) || state.busy.size > 0) return false;
      const completed = !state.failed && !state.aborted;
      state.aborted = false;
      return completed;
    }
    case "session.error":
      if (child || !state.busy.has(sessionId)) return false;
      if (properties.error?.name === "MessageAbortedError") state.aborted = true;
      else {
        state.failed = true;
        // Replace any earlier limit, including on a failed sign-in.
        const name = properties.error?.name;
        state.failure = name === "APIError" ? apiErrorReason(properties.error.data)
          : name === "ProviderAuthError" ? undefined : "provider_error";
      }
      return false;
    // A subagent's prompt still needs the person, so these count for any session.
    case "permission.asked":
      state.pending.set(properties.id, { sessionId, attention: "approval_required" });
      return false;
    case "question.asked":
      state.pending.set(properties.id, { sessionId, attention: "input_required" });
      return false;
    case "permission.replied":
    case "question.replied":
    case "question.rejected":
      state.pending.delete(properties.requestID);
      return false;
    default:
      return false;
  }
}

function currentAttention(state) {
  const waitingFor = new Set([...state.pending.values()].map((request) => request.attention));
  if (waitingFor.has("approval_required")) return "approval_required";
  if (waitingFor.has("input_required")) return "input_required";
  return state.failed ? "error" : "none";
}

/** The fenced report for the current state, or nothing if the Host has it. */
export function nextOpenCodeReport(state, fence, completed, requestId) {
  const attention = currentAttention(state);
  const activity = attention === "none" && state.busy.size > 0 ? "working" : "waiting";
  const turnFailure = attention === "error" ? state.failure : undefined;
  const key = `${activity}/${attention}/${turnFailure ?? ""}`;
  const turnCompleted = completed && activity === "waiting" && attention === "none";
  if (key === state.reported && !turnCompleted) return undefined;
  state.reported = key;
  return managedStateReport(fence, {
    request_id: requestId, activity, attention, turn_completed: turnCompleted,
    ...(turnFailure ? { turn_failure: turnFailure } : {}),
  });
}
