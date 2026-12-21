import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { BACKEND_WORKFLOW_DEADLINE_MS, performBackendProfileRequest } from "./backend-transport.mjs";
import { sameAgentRuntimeFence } from "./contracts/agent-runtime.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { resumeLoginReason } from "./runtime-source-busy.mjs";

const AGENT_CONVERSATION_RECOVER = "agent_conversation.recover";
/** The backend's recover relaunches a provider whose process ended. Before it
 * did, recover answered with the same runtime, as for a running provider. */
const AGENT_CONVERSATION_RECOVER_PROVIDER_EXIT = "agent_conversation.recover.provider_exit.v1";


/** The backend's refusal codes carry no guidance; this command owns it. */
const REFUSAL_GUIDANCE = {
  agent_conversation_conflict:
    "This Agent's runtime changed since it was read, for example it switched mode or another client recovered it. Inspect it with the Status command, then run Recover again.",
  agent_conversation_runtime_unavailable:
    "The backend could not relaunch this Agent's provider now. Inspect it with the Status command, then run Recover again.",
};

/** What follows a Resume refused for the session's own login, by the code it
 * kept. Nothing was restarted. A login that changed stays refused until the
 * Agent is switched to its account again, which reads that login anew; a
 * Resume doesn't switch by itself, since what was added under the account
 * may be another account (#2662, #2877). */
const LOGIN_REFUSAL_NEXT = {
  agent_conversation_conflict:
    "Switch it to that account again with dure runs switch-account to resume with it. Nothing was restarted.",
  agent_conversation_runtime_unavailable:
    "Once that account can be used again, run Recover again. Nothing was restarted.",
};

/** A Resume the backend refused for the session's own login, in its words;
 * undefined for any other failure. */
function loginRefusal(error) {
  const reason = resumeLoginReason(error);
  const next = LOGIN_REFUSAL_NEXT[error.remoteCode];
  return reason && next ? { ...error, message: `${reason} ${next}` } : undefined;
}

function withRecoverGuidance(error, profile) {
  if (["backend_transport_capability_missing", "backend_transport_profile_capability_missing"].includes(error.code) &&
      [AGENT_CONVERSATION_RECOVER, AGENT_CONVERSATION_RECOVER_PROVIDER_EXIT].includes(error.capability)) {
    return { ...error, message: "This backend cannot relaunch a Chat Agent whose provider ended. " +
      `${backendUpdateAdvice(profile)}. Then run Recover again. Nothing was restarted.` };
  }
  const guidance = REFUSAL_GUIDANCE[error.remoteCode];
  return guidance ? { ...error, message: guidance } : error;
}

/**
 * Ask the backend to relaunch a Chat Agent's provider on the same conversation,
 * through the same recover the app uses. The backend owns liveness: it
 * relaunches only a provider it no longer finds running and leaves a running
 * one as it is, so a repeat never replaces a live provider. `relaunched` says
 * whether the returned binding names a new provider runtime, and `refused`
 * that the backend refused it for the session's own login, so nothing
 * started.
 */
export async function recoverAgentConversation({
  backend, expectedBinding, requestId, requestBackend = performBackendProfileRequest,
}) {
  const deadlineMs = BACKEND_WORKFLOW_DEADLINE_MS;
  let response;
  try {
    response = await requestBackend(
      { ...backend.profile, deadlineMs },
      { requestId, operation: AGENT_CONVERSATION_RECOVER,
        requiredCapabilities: [AGENT_CONVERSATION_RECOVER, AGENT_CONVERSATION_RECOVER_PROVIDER_EXIT],
        body: { schemaVersion: 1, expectedBinding } },
      { ...backend.transportOptions, deadlineMs },
    );
  } catch (error) {
    const failure = backendRequestFailure(error, backend.profile);
    const refused = loginRefusal(failure);
    return refused ? { ok: false, refused: true, error: refused }
      : { ok: false, error: withRecoverGuidance(failure, backend.profile) };
  }
  const binding = response?.result?.binding;
  if (!record(binding) || binding.agentId !== expectedBinding.agentId ||
      binding.interactionSessionId !== expectedBinding.interactionSessionId || !record(binding.runtime)) {
    return { ok: false, error: { code: "agent_conversation_recover_receipt_invalid",
      message: "The backend did not confirm this Agent's conversation after recovery. Inspect it with the Status command before running Recover again." } };
  }
  return { ok: true, backend: response.backend, binding,
    relaunched: !sameAgentRuntimeFence(binding.runtime, expectedBinding.runtime) };
}
