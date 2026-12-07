// The account a Run uses when it names none and the app cannot be reached: the
// one that app last selected. An app publishes its selection, as account IDs,
// to its own backend on this computer. The account is then checked on the
// backend the Run starts on, which may be another one.
import { AppControlClientError } from "./app-control-client.mjs";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { observedLogins, readRegisteredAccounts } from "./recovery-accounts.mjs";

/** The account ID this app selected, null for the provider's default login,
 * or undefined from a backend that records no selections. */
function selectedAccountId(result, appChannel) {
  if (!Array.isArray(result?.selectedAccounts)) return undefined;
  return result.selectedAccounts.find((selected) => selected?.appChannel === appChannel)?.referenceId ?? null;
}

const loginOf = (accounts, accountId) => accounts?.find((account) =>
  account.referenceId === accountId || account.aliasReferenceIds.includes(accountId));

/** Why a launch on this login would not start on a signed-in account, or
 * undefined. What the backend does not report is not a reason. */
function unusable(login, result) {
  if (!login) return "is not registered";
  if (login.signedIn === false) return "is signed out";
  // The backend observes every login whose profile directory it can open.
  return observedLogins(result)?.has(login.credentialGeneration) === false
    ? "has no usable profile directory" : undefined;
}

/** The execution profile of the account the app on `appChannel` last selected,
 * or undefined when its backend cannot say which that is. An account that
 * cannot be used is refused by name: no other login replaces it. */
export async function resolveAppSelectedAccount({ providerId, appChannel, backend, resolveAppBackend, requestBackend }) {
  const read = (from) => readRegisteredAccounts({ providerId, backend: from, requestBackend });
  const appBackend = backend.profile.id === APP_BACKEND_ID ? backend : await resolveAppBackend();
  if (!appBackend.profile) return undefined;
  let recorded;
  try {
    recorded = await read(appBackend);
  } catch {
    return undefined;
  }
  const accountId = selectedAccountId(recorded.result, appChannel);
  if (accountId === undefined) return undefined;
  if (accountId === null) return { kind: "provider_default" };
  const target = appBackend === backend ? recorded : await read(backend);
  const login = loginOf(target.accounts, accountId);
  const reason = unusable(login, target.result);
  if (reason) {
    const { name, profileName } = loginOf(recorded.accounts, accountId) ?? {};
    const backendId = backend.profile.id;
    throw new AppControlClientError("agent_launch_account_unavailable",
      `The app cannot be reached, and the ${providerId} account it last selected, ${name ?? profileName ?? accountId}, ` +
      `${reason} on backend ${backendId}. Nothing was started. Choose an account with --account ` +
      `(dure accounts list ${providerId} --backend ${backendId} shows them), or use the provider's own login with --account default.`);
  }
  return { kind: "credential_reference", reference_id: accountId, credential_generation: login.credentialGeneration };
}
