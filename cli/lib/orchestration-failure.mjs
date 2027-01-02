import { backendTransportErrorReport } from "./backend-transport.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";

function hostObservationPending(error) {
  return backendRefusalCode(error) === "orchestration_session_unavailable" &&
    ["hmux_descriptor_timeout", "hmux_descriptor_unavailable"].includes(error.details.reasonCode);
}

function sessionBindingMissing(error) {
  return backendRefusalCode(error) === "orchestration_generation_conflict" &&
    error.details.reasonCode === "session_agent_binding_missing";
}

// On first launch the provider can observe a live Host before the Agent
// has bound it. Only its own start hook waits for that particular binding.
export function sessionStartPending(error, method) {
  return (hostObservationPending(error) && error.details.disposition === "retry_same") ||
    (method === "run.create" && sessionBindingMissing(error) && error.details.disposition === "stale_generation");
}

/** Whether `run.create` may have been refused because the Session's inbox
 * already exists. A backend that publishes a resumed Session also moves the
 * inbox of the Session it replaces, so a caller that read the Session as
 * unassigned just before can meet that inbox when it enrolls (#4034). The
 * backend names no reason for this conflict; reading the context again tells. */
export function sessionInboxMayExist(error) {
  return backendRefusalCode(error) === "orchestration_generation_conflict" &&
    error.details.reasonCode === undefined;
}

// Only derive guidance from known codes. Backend messages may contain private
// paths or provider output and must not be copied into CLI/MCP responses.
// No refusal below changes by resending the same request, so the hint is
// terminal even when an older backend still reports retry_same.
const TERMINAL_REFUSALS = Object.freeze({
  agent_goal_interaction_profile_unsupported:
    "This agent runs in a terminal (native CLI), and Dure goals go on only in Chat (a structured conversation). " +
    "You cannot start a new goal or set one active here, but if this agent already has a goal you can still mark it " +
    "complete or paused with agent_goal_put. To continue an active goal, a person can switch this agent back to Chat; " +
    "do not switch it yourself or resend the same request, as retrying cannot succeed.",
  agent_goal_conversation_not_found:
    "The backend has no conversation for this agentId, so it cannot store a goal for it. Use the agent ID from the Dure conversation context or run receipt; retrying the same request cannot succeed.",
  agent_scope_owner_only:
    "Only the owner can edit a Run's scope card. Agents may read their own and peer scope cards with agent_scope_get / agent_scope_history (or dure runs scope), but cannot modify them; retrying cannot succeed.",
  agent_scope_conflict:
    "The scope card changed before this edit was saved, or that idempotencyKey was already used with different input. Read the latest revision before retrying.",
  orchestration_interaction_profile_unsupported:
    "This agent runs on its Chat runtime (a structured conversation such as the app's chat), and the Dure orchestration inbox and completion reports reach only an agent that runs a native CLI (a provider terminal). Orchestration is unavailable for this agent: report your result in this conversation, and do not resend the lookup, restart the agent, or create another Run; retrying cannot succeed.",
  orchestration_request_invalid:
    "The request body is invalid. Correct it using the tool's input schema or the dure-orchestration skill before resubmitting; retrying the unchanged body cannot succeed.",
  orchestration_idempotency_conflict:
    "This idempotencyKey was already committed for a different request. Reuse an idempotencyKey only with the exact original request, or use a new idempotencyKey for a different operation; for an Event read, read without acknowledgement or acknowledge at or ahead of the current checkpoint. Retrying the same request cannot succeed.",
});

export function orchestrationFailureDetail(error) {
  const detail = backendTransportErrorReport(error).error;
  if (Object.hasOwn(TERMINAL_REFUSALS, detail.remoteCode)) {
    return { ...detail, disposition: "terminal", message: TERMINAL_REFUSALS[detail.remoteCode] };
  }
  if (detail.remoteCode === "orchestration_method_unsupported") {
    return { ...detail, message:
      "The backend does not accept this orchestration method. Methods are dotted names such as " +
      "interaction.get or events.read (see dure orchestration --help); MCP tool names run with " +
      "dure orchestration tool. A backend older than this client may not offer the method yet; " +
      "retrying the same method cannot succeed." };
  }
  if (detail.remoteCode === "orchestration_generation_conflict" &&
      detail.reasonCode === "hmux_session_exited") {
    return { ...detail, message:
      "This managed Session generation has exited, so it no longer owns an orchestration inbox. " +
      "If it is this process's own Session, this process outlived a restart or account switch " +
      "(for example a background fork): stop acting from it and continue in the Agent's current " +
      "Session, which `dure runs show <agent>` names; its tools resolve the moved inbox automatically. " +
      "If it is a destination Session, resolve that Agent's current Session before sending. " +
      "Retrying from this generation cannot succeed." };
  }
  if (sessionBindingMissing(error)) {
    return { ...detail, message:
      "This managed Session is live, but no Dure Agent binds it as its current Session, so it " +
      "cannot report through orchestration. If the Agent was just restarted or switched accounts, " +
      "that restart has not published its binding: `dure runs resume <agent>` shows it and prints " +
      "the command that finishes it. Otherwise the provider was started outside a Dure Agent; " +
      "`dure runs show <agent>` names the Agent's current Session. Retrying the same lookup " +
      "cannot succeed until that binding changes; do not create another Run." };
  }
  if (detail.remoteCode === "orchestration_generation_conflict" &&
      detail.reasonCode === "session_dispatch_unassigned") {
    return { ...detail, message:
      "This managed Session is live, but no Dispatch binds its current generation, so it has " +
      "no durable inbox to receive a message yet. The agent in that Session opens one when it " +
      "resolves its own orchestration context (its session-start hook or " +
      "orchestration_context_get_current). Some providers get their inbox tools from Dure's " +
      "stable CLI on the agent's host: an agy agent opens no inbox on a host without it. " +
      "If it was just restarted or switched accounts, " +
      "`dure runs resume <agent>` shows whether that restart's binding is still unpublished and " +
      "prints the command that finishes it. Until the inbox opens, reach the agent without it, " +
      "for example with `dure send` without --track; resending the same message cannot succeed." };
  }
  if (!error?.details?.nextStep) {
    if (detail.code === "backend_transport_malformed_response" && detail.reasonCode === "empty_response") {
      return { ...detail, message:
        "The backend closed the connection without returning a response. Retry the same request shortly (if this was a write, reuse the same idempotency key or check current state first)." };
    }
    const retryableDisposition = detail.disposition === undefined || detail.disposition === "retry_same";
    if (retryableDisposition && detail.remoteCode === "orchestration_store_unavailable") {
      return { ...detail, message: detail.reasonCode === "adapter_busy"
        ? "The backend's orchestration store was busy with concurrent writes. Retry the same request shortly (if this was a write, reuse the same idempotency key or check current state first)."
        : "The backend's orchestration store is temporarily unavailable. Retry the same request shortly (if this was a write, reuse the same idempotency key or check current state first)." };
    }
    if (retryableDisposition && detail.remoteCode === "backend_request_deadline_exceeded") {
      return { ...detail, message:
        "The backend did not finish the request before its response deadline while busy. Retry the same request shortly (if this was a write, reuse the same idempotency key or check current state first)." };
    }
    if (retryableDisposition && detail.remoteCode === "backend_busy") {
      return { ...detail, message:
        "All of the backend's request slots are in use; retry the same request shortly." };
    }
    if (retryableDisposition && detail.remoteCode === "recovering") {
      return { ...detail, message:
        "The backend is switching to a new generation; retry the same request shortly." };
    }
  }
  if (detail.remoteCode !== "orchestration_session_unavailable") return detail;
  let message;
  if (detail.reasonCode === "hmux_runtime_identity_changed") {
    message = "The backend's Hmux runtime changed after startup. Restart the Dure app that owns this backend, reconnect the orchestration tools, then retry the same context lookup.";
  } else if (hostObservationPending(error)) {
    message = "The backend could not observe the managed session. Retry the same context lookup after connectivity recovers; do not reset the Dispatch or create another Run.";
  } else {
    message = "The backend could not validate the session observation. Run dure diagnostics --json and include this reason code in feedback if it persists; do not reset the Dispatch or create another Run.";
  }
  return { ...detail, message };
}
