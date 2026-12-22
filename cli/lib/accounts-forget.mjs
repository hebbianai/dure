// `dure accounts forget`: forgets one account ID on a backend (#3202). The
// login stays signed in and its folder stays on the backend's host, with the
// folder's other IDs; agents already on the account keep running on it, and
// new agents, switches and recovery no longer take the ID. A Dure app on the
// backend's computer registers every account it lists when it starts, so one
// it still lists comes back; removing it there forgets it for good. The CLI
// and other clients call the same backend operation.
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";

const FORGET_OPERATION = "provider_credential_profile.forget";
export const FORGET_CAPABILITY = "provider_credential_profile.forget.v1";

export async function forgetAccount({ providerId, accountId, json }, { backend, requestBackend, output, refuse }) {
  const unsupported = backendCapabilityUnsupported(backend, FORGET_CAPABILITY, "forget an account");
  if (unsupported) return refuse(unsupported);
  const { result } = await requestBackend(backend.profile, {
    operation: FORGET_OPERATION, requiredCapabilities: [FORGET_CAPABILITY],
    body: { schemaVersion: 1, providerId, referenceId: accountId },
  }, backend.transportOptions);
  const forgotten = result?.schemaVersion === 1 ? result.forgotten : undefined;
  if (forgotten?.providerId !== providerId || forgotten?.referenceId !== accountId ||
      typeof forgotten?.registered !== "boolean") {
    // The transport's own code for an answer that is not the operation's.
    return refuse({ code: "backend_transport_malformed_response",
      message: "The backend returned an invalid answer to forgetting an account." });
  }
  const { registered } = forgotten;
  const backendId = backend.profile.id;
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.forget", complete: true,
    backend: backendId, providerId, accountId, registered })
    : registered
      ? `Forgot ${providerId} account ID ${accountId} on backend ${backendId}: new agents, switches and ` +
        "recovery no longer take this ID. Its folder and sign-in stay there, and agents already on it keep running. " +
        "A Dure app on that computer that still lists the account registers it again when it next starts, so remove it there."
      : `Backend ${backendId} has no ${providerId} account ${accountId} registered, so nothing was forgotten.`);
  return true;
}

/** What a refused forget means for the person, by code. */
export function forgetGuidance(failure, _subject, profile) {
  const reason = failure.reasonCode ?? failure.remoteCode ?? failure.code;
  if ([reason, failure.code].some((code) =>
    ["backend_capability_unsupported", "backend_operation_unsupported"].includes(code))) {
    return `Backend ${profile?.id} predates dure accounts forget. ${backendUpdateAdvice(profile)}.`;
  }
  return undefined;
}
