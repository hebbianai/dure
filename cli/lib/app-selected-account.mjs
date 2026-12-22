// The account a Run uses when it names none and the app cannot be reached: the
// one that app last selected. An app publishes its selection, as account IDs,
// to its own backend on this computer. The account is then checked on the
// backend the Run starts on, which may be another one.
import { AppControlClientError } from "./app-control-client.mjs";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { observedLogins, readRegisteredAccounts } from "./recovery-accounts.mjs";

const SIGNED_OUT = "is signed out";
const NO_DIRECTORY = "has no usable profile directory";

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
    ? NO_DIRECTORY : undefined;
}

const chooseAnother = (providerId, backendId) => `Choose an account with --account ` +
  `(dure accounts list ${providerId} --backend ${backendId} shows them), or use the provider's own login with --account default.`;

/** The refusal for an answering app that could not register its selected
 * account on the Run's backend, which has no folder for it. That backend
 * says so with its code alone, and the app passes the code on. */
export function selectedAccountNotOnBackend(error, { providerId, backendId }) {
  if (error?.code !== "agent_launch_account_unavailable" || error.message !== "provider_credential_profile_unavailable") return undefined;
  return new AppControlClientError(error.code, `The ${providerId} account selected in the app ${NO_DIRECTORY} ` +
    `on backend ${backendId}. Nothing was started. ${chooseAnother(providerId, backendId)}`, { cause: error });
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
      `The ${providerId} account the app last selected, ${name ?? profileName ?? accountId}, ` +
      `${reason} on backend ${backendId}. Nothing was started. ` +
      (reason === SIGNED_OUT ? `If it is signed in again, start on it with --account ${accountId}. ` : "") +
      chooseAnother(providerId, backendId));
  }
  return { kind: "credential_reference", reference_id: accountId,
    credential_generation: loginOf(target, accountId).credentialGeneration };
}
