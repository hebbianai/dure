import { fullAccountWindow } from "./contracts/account-switch-limit.mjs";
import { drawnName } from "./contracts/drawn-name.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { LOGIN_OBSERVATION_CAPABILITY, observedLogins, readRegisteredAccounts } from "./recovery-accounts.mjs";
import { readRegisteredAccountProfiles, registeredAccountLabel, registeredAccountUnavailableMessage,
  selectRegisteredAccount } from "./registered-account-profiles.mjs";
import { limitResetTime } from "./usage-pace.mjs";

/** Keep the override on every runs switch-account command. The lower-level
 * runtime switch retry takes only the original transition arguments. */
export const switchAccountArgs = (account, anyway, ...options) =>
  ["--account", account, ...options, ...(anyway ? ["--anyway"] : [])];

export async function readSwitchTarget({ providerId, requested, backend, requestBackend }) {
  // A move to the default can still change the account the agent leaves.
  const profiles = requested === "default" && !PROVIDERS[providerId]?.accountsThroughDure ? []
    : await readRegisteredAccountProfiles({ providerId, backend, requestBackend });
  if (!profiles) return { error: { code: "account_switch_profiles_invalid",
    message: "The backend returned invalid credential profile handles." } };
  if (requested === "default") return { profiles };
  const profile = selectRegisteredAccount(profiles, requested);
  if (!profile) return { error: { code: "account_switch_account_unavailable", message: registeredAccountUnavailableMessage({
    providerId, account: requested, profiles, backendId: backend.profile.id }) } };
  return { profiles, profile, accountLabel: registeredAccountLabel(profiles, profile) };
}

/** Observe only the chosen login where supported. A missing reading, including
 * one for a generation replaced since selection, cannot veto a switch. */
export async function switchLimitMessage({ profile, accountLabel, providerId, model, backend, requestBackend }) {
  if (!profile.canObserveLogin && !backend.profile.expected?.capabilities?.includes(LOGIN_OBSERVATION_CAPABILITY)) return;
  let listing;
  try {
    listing = await readRegisteredAccounts({ providerId, backend, requestBackend, includeProfileNames: false,
      observation: profile.canObserveLogin ? { observeLogin: profile.referenceId } : undefined });
  } catch {
    return;
  }
  if (listing.result?.schemaVersion !== 1 || !listing.accounts?.some((account) =>
    account.credentialGeneration === profile.credentialGeneration &&
    (account.referenceId === profile.referenceId || account.aliasReferenceIds.includes(profile.referenceId)))) return;
  const usage = observedLogins(listing.result)?.get(profile.credentialGeneration)?.usage;
  // LoginUsageV1 omits paid_usage. Claude extra usage can cover a full
  // general window, but does not clear a model's own weekly limit.
  const limit = fullAccountWindow(usage, model, Date.now(), { requireScopedLimit: providerId === "claude" });
  if (!limit) return;
  const label = /\S@\S/u.test(accountLabel) ? profile.referenceId : drawnName(accountLabel);
  const scope = limit.scope ? ` for ${limit.scope}` : "";
  return `${label} has used up its ${limit.window} limit${scope} until ${limitResetTime(limit.resetsAtMs)}. ` +
    "To move the agent there all the same, add --anyway.";
}
