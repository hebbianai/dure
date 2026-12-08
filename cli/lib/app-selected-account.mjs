// The account a Run uses when it names none and the app cannot be reached: the
// one that app last selected. An app publishes its selection, as account IDs,
// to its own backend on this computer. The account is then checked on the
// backend the Run starts on, which may be another one.
import { AppControlClientError } from "./app-control-client.mjs";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { observedLogins, readRegisteredAccounts } from "./recovery-accounts.mjs";

const SIGNED_OUT = "is signed out";

const recordsSelections = (result) => Array.isArray(result?.selectedAccounts);

/** The account ID this app selected, or null for the provider's default login. */
const selectedAccountId = (result, appChannel) =>
  result.selectedAccounts.find((selected) => selected?.appChannel === appChannel)?.referenceId ?? null;

const loginOf = ({ accounts }, accountId) => accounts?.find((account) =>
  account.referenceId === accountId || account.aliasReferenceIds.includes(accountId));

/** Why a launch on this account would not start signed in, as far as this
 * read of the backend says, or undefined. */
function unusable(read, accountId) {
  const login = loginOf(read, accountId);
  if (!login) return "is not registered";
  if (login.signedIn === false) return SIGNED_OUT;
  // An observed login is left out when its profile directory cannot be opened.
  return observedLogins(read.result)?.has(login.credentialGeneration) === false
    ? "has no usable profile directory" : undefined;
}

/** The execution profile of the account the app on `appChannel` last selected,
 * or undefined when its backend cannot say which that is. An account that
 * cannot be used is refused by name: no other login replaces it. */
export async function resolveAppSelectedAccount({ providerId, appChannel, backend, resolveAppBackend, requestBackend }) {
  const read = (from, observation = {}) =>
    readRegisteredAccounts({ providerId, backend: from, requestBackend, observation });
  const appBackend = backend.profile.id === APP_BACKEND_ID ? backend : await resolveAppBackend();
  if (!appBackend.profile) return undefined;
  let recorded;
  try {
    recorded = await read(appBackend);
  } catch {
    return undefined;
  }
  if (!recordsSelections(recorded.result)) return undefined;
  const accountId = selectedAccountId(recorded.result, appChannel);
  if (accountId === null) return { kind: "provider_default" };
  let target = appBackend === backend ? recorded : await read(backend);
  // Observing a login starts the provider's own check, so only the account
  // about to launch is observed, and it decides: an agent's report that the
  // login was signed out may predate a new sign-in. Backends learned to
  // observe one login when they began to record selections.
  if (loginOf(target, accountId) && recordsSelections(target.result)) {
    target = await read(backend, { observeLogin: accountId });
  }
  const reason = unusable(target, accountId);
  if (reason) {
    const { name, profileName } = loginOf(recorded, accountId) ?? {};
    const backendId = backend.profile.id;
    throw new AppControlClientError("agent_launch_account_unavailable",
      `The app cannot be reached, and the ${providerId} account it last selected, ${name ?? profileName ?? accountId}, ` +
      `${reason} on backend ${backendId}. Nothing was started. ` +
      (reason === SIGNED_OUT ? `If it is signed in again, start on it with --account ${accountId}. ` : "") +
      `Choose an account with --account ` +
      `(dure accounts list ${providerId} --backend ${backendId} shows them), or use the provider's own login with --account default.`);
  }
  return { kind: "credential_reference", reference_id: accountId,
    credential_generation: loginOf(target, accountId).credentialGeneration };
}
