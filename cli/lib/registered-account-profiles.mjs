import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import {
  agentRanLogins, blockedProfileFolders, onThisComputer, ownConversationFolders, recoveryListing,
  registeredAccountNames, signedOutLogins,
} from "./recovery-accounts.mjs";

/** Credential profiles registered on one backend: the exact handles runtime
 * switches and Runs launch with, each with the names `dure accounts list`
 * shows for it. `agentRan` says whether Dure ran an Agent on the profile's
 * login, absent from a backend that does not say; `keptFolder` is where an
 * account that has conversations of its own keeps them once a switch makes it
 * share them, null for one that needs no change, and absent from a backend
 * that does not say; `blocked` names conflicting own entries in the folder
 * when `provider_recovery.get` reported `blockedProfiles` (#3530).
 * `recoveryListed` says whether the recovery list names the login, absent
 * while recovery switches no account. Returns null for an invalid response
 * so callers refuse instead of guessing a generation. */
export async function readRegisteredAccountProfiles({ providerId, backend, requestBackend }) {
  const { result } = await requestBackend(backend.profile, {
    operation: "provider_recovery.get", requiredCapabilities: ["account_recovery.v1"],
    body: { schemaVersion: 1, providerId },
  }, backend.transportOptions);
  const profiles = result?.profiles;
  if (result?.schemaVersion !== 1 || !Array.isArray(profiles) || profiles.some((profile) =>
    profile?.schemaVersion !== 1 || profile.providerId !== providerId ||
    !isDureDomainIdV1(profile.referenceId) || !isDureDomainIdV1(profile.credentialGeneration))) {
    return null;
  }
  const namesOf = registeredAccountNames({ providerId, result, local: onThisComputer(backend.profile) });
  const agentRan = agentRanLogins(result, providerId);
  const keptFolders = ownConversationFolders(result, providerId);
  const blockedFolders = blockedProfileFolders(result, providerId);
  const signedOut = signedOutLogins(result, providerId);
  const listed = recoveryListing(result.policy);
  return profiles.map(({ referenceId, credentialGeneration }) => ({ referenceId, credentialGeneration,
    ...namesOf({ referenceId, credentialGeneration }),
    // A backend that records app selections also understands observeLogin.
    canObserveLogin: Array.isArray(result.selectedAccounts),
    ...(agentRan ? { agentRan: agentRan.has(credentialGeneration) } : {}),
    ...(listed ? { recoveryListed: listed(referenceId, credentialGeneration) } : {}),
    ...(signedOut.has(credentialGeneration) ? { signedOut: true } : {}),
    ...(blockedFolders?.has(credentialGeneration) ? { blocked: blockedFolders.get(credentialGeneration) } : {}),
    ...(keptFolders ? keptFolders.get(credentialGeneration) ?? { keptFolder: null } : {}) }));
}

/** Pick an alternative registered account when the requested target's folder
 * is occupied (#3530). Prefers the backend-selected `preferredId` when given,
 * else the first unblocked, not-signed-out login on the recovery list (or any
 * registered login) other than the source and blocked target. */
export function alternativeAccountProfile(profiles, { sourceProfile, targetProfile, preferredId } = {}) {
  const excludedIds = new Set([sourceProfile?.reference_id, targetProfile?.referenceId].filter(Boolean));
  const excludedGenerations = new Set(
    [sourceProfile?.credential_generation, targetProfile?.credentialGeneration].filter(Boolean),
  );
  const usable = (candidate) =>
    !excludedIds.has(candidate.referenceId) &&
    !excludedGenerations.has(candidate.credentialGeneration) &&
    !candidate.blocked &&
    !candidate.signedOut;
  if (preferredId) {
    const preferred = profiles.find((candidate) => candidate.referenceId === preferredId && usable(candidate));
    if (preferred) return preferred;
  }
  return profiles.find((candidate) => candidate.recoveryListed === true && usable(candidate)) ??
    profiles.find(usable);
}

/** Whether `account` is the login's name, in any case as the backend compares
 * names (#2659), or its folder's name. */
function namesLogin({ name, profileName }, account) {
  return (typeof name === "string" && name.toLowerCase() === account.toLowerCase()) ||
    profileName === account;
}

/** The one login an account ID or name selects, as its profile. An exact ID
 * comes first, and one the backend returned twice selects none. Several IDs
 * can name one login; a name that several logins share selects none. */
export function selectRegisteredAccount(profiles, account) {
  const byId = profiles.filter((profile) => profile.referenceId === account);
  if (byId.length) return byId.length === 1 ? byId[0] : undefined;
  const named = profiles.filter((profile) => namesLogin(profile, account));
  return new Set(named.map((profile) => profile.credentialGeneration)).size === 1
    ? named.find((profile) => profile.name) ?? named[0] : undefined;
}

/** The name that selects this login, or its account ID when no name does. */
export function registeredAccountLabel(profiles, profile) {
  return [profile.name, profile.profileName].find((name) => name &&
    selectRegisteredAccount(profiles, name)?.credentialGeneration === profile.credentialGeneration) ?? profile.referenceId;
}

export function registeredAccountUnavailableMessage({ providerId, account, profiles, backendId }) {
  const choices = new Set(profiles.map((profile) => registeredAccountLabel(profiles, profile)));
  const shared = profiles.some((profile) => namesLogin(profile, account));
  return `${shared ? `Several ${providerId} accounts on backend ${backendId} are named ${account}.`
    : `${providerId} account ${account} is not registered on backend ${backendId}.`} ` +
    `Usable accounts: ${[...choices].join(", ") || "none"}. ` +
    `dure recovery get ${providerId} --backend ${backendId} lists them.`;
}
