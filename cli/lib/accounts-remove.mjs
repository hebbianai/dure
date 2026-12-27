// `dure accounts remove`: removes an account whose login stays in its own
// folder on the backend's host. The backend asks the provider to sign it out
// there, deletes the folder with its login, and forgets it.
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { SIGN_IN_CAPABILITY, wordList } from "./recovery-accounts.mjs";

const REMOVE_OPERATION = "provider_credential_profile.remove";
/** The provider signs the account out before the folder goes, which the
 * backend gives 30 s; the request outlasts that. */
const REMOVE_DEADLINE_MS = 60_000;

/** The providers whose accounts Dure removes with their login. */
export const REMOVABLE_PROVIDERS = Object.keys(PROVIDERS)
  .filter((providerId) => PROVIDERS[providerId].accountsThroughDure);

export async function removeAccount({ providerId, accountId, json }, { backend, requestBackend, output, refuse }) {
  // Served with the sign-in: a backend that signs providers in removes them.
  const unsupported = backendCapabilityUnsupported(backend, SIGN_IN_CAPABILITY, "remove an account");
  if (unsupported) return refuse(unsupported);
  const { result } = await requestBackend(backend.profile, {
    operation: REMOVE_OPERATION, requiredCapabilities: [SIGN_IN_CAPABILITY],
    body: { schemaVersion: 1, providerId, accountId },
  }, { ...backend.transportOptions,
    deadlineMs: Math.max(backend.transportOptions?.deadlineMs ?? 0, REMOVE_DEADLINE_MS) });
  const removed = result?.schemaVersion === 1 ? result.removed : undefined;
  const signedOut = removed?.signedOut ?? null;
  if (removed?.providerId !== providerId || removed?.accountId !== accountId ||
      ![true, false, null].includes(signedOut)) {
    return refuse({ code: "accounts_remove_response_invalid",
      message: "The backend returned an invalid account removal." });
  }
  const backendId = backend.profile.id;
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.remove", complete: true,
    backend: backendId, providerId, accountId, signedOut })
    : signedOut === true
      ? `Signed ${providerId} account ${accountId} out on backend ${backendId} and removed it with its sign-in.`
      : `Removed ${providerId} account ${accountId} and its sign-in from backend ${backendId}. ` +
        `${providerId} could not sign it out first, so the sign-in may stay valid at the provider ` +
        "until it expires; its files are deleted.");
  return true;
}

/** What a refused removal means for the person, by code. */
export function removeGuidance(failure, { providerId, accountId }, profile) {
  const backendId = profile?.id;
  const reason = failure.reasonCode ?? failure.remoteCode ?? failure.code;
  // A backend that signs providers in but predates removal answers that it
  // has no such operation.
  if ([reason, failure.code].some((code) =>
    ["backend_capability_unsupported", "backend_operation_unsupported"].includes(code))) {
    return `Backend ${backendId} predates dure accounts remove. ${backendUpdateAdvice(profile)}.`;
  }
  if (reason === "provider_account_sign_in_running") {
    return `A sign-in still runs in ${providerId} account ${accountId} on backend ${backendId}. ` +
      "Let it finish or end it, then remove the account.";
  }
  if (reason === "provider_account_remove_unsupported") {
    return `dure accounts remove removes only ${wordList(REMOVABLE_PROVIDERS, "and")} accounts, whose ` +
      `sign-in Dure keeps in the account's own folder; it can't remove a ${providerId} account. ` +
      `dure accounts forget ${providerId} --account ${accountId} --backend ${backendId} forgets it on ` +
      "the backend and keeps its folder and sign-in.";
  }
  if (reason === "provider_account_not_found") {
    return `Backend ${backendId} has no ${providerId} account ${accountId}. ` +
      `dure accounts list ${providerId} --backend ${backendId} shows its accounts.`;
  }
  return undefined;
}
