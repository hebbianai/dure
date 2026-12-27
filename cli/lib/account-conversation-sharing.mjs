// What a switch does to the folders of a provider that finds a conversation by
// the account folder it runs on (#2046): to keep the conversation, both
// accounts share the person's. An account with conversations of its own is
// changed by the first switch that needs it, and only when the person agreed.
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { isSharingRefusal } from "./contracts/conversation-sharing-refusal.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { refuseAgreementByAgent } from "./person-agreement.mjs";

/** The flag that agrees to it. Confirming the restart never does. */
export const SHARE_CONVERSATIONS_FLAG = "--share-conversations";

/** Refuses the flag inside an Agent's session, before anything else is done. */
export const refuseSharingByAgent = (scope) => refuseAgreementByAgent({ ...scope, flag: SHARE_CONVERSATIONS_FLAG,
  decision: "it decides how somebody's conversations are stored and listed",
  elsewhere: "switch this agent in the Dure app, from its account menu" });

/** The accounts this switch changes, each with the folder that keeps its own
 * conversations. `sourceAccount` is the account ID the Agent runs on, null for
 * the provider's own login. It is undefined for a stopped Agent on a backend before #2733,
 * which doesn't say it: any of the others may be it, so each is listed as possible. */
export function accountsToShare({ profiles, sourceAccount, target, labelOf }) {
  return profiles.filter(({ keptFolder, referenceId }) => keptFolder &&
    (referenceId === target || sourceAccount === undefined || referenceId === sourceAccount))
    .map((profile) => ({ account: profile.referenceId, accountLabel: labelOf(profile), keptFolder: profile.keptFolder,
      ...(profile.staysBehind ? { staysBehind: profile.staysBehind } : {}),
      ...(profile.referenceId !== target && sourceAccount === undefined ? { possible: true } : {}) }));
}

/** What the person agrees to with the flag. */
export function sharingLines({ providerId, sharesConversations = [] }) {
  if (sharesConversations.length === 0) return [];
  const provider = providerLabel(providerId);
  const names = (wanted) => sharesConversations.filter(({ possible }) => Boolean(possible) === wanted)
    .map(({ accountLabel }) => accountLabel).join(", ");
  const [certain, possible] = [names(false), names(true)];
  return [
    `To keep the conversation, this switch makes an account share its conversations: from then on they are listed ` +
      `together with those of your other ${provider} accounts, also in ${provider} outside Dure.`,
    ...(certain ? [`It changes: ${certain}.`] : []),
    ...(possible ? [`It ${certain ? "also " : ""}changes the account this stopped Agent last ran on, if that is ${possible}.`] : []),
    "Sign-ins and project permissions stay with their accounts. The old folders stay as they were:",
    ...sharesConversations.map(({ accountLabel, keptFolder }) => `  ${accountLabel}: ${keptFolder}`),
    ...staysBehindLines({ sharesConversations }),
  ];
}

/** The files that are in an old folder only, also once the switch is done. No
 * conversation is ever one: the backend refuses the switch instead. */
export const staysBehindLines = ({ sharesConversations = [] }) => sharesConversations
  .filter(({ staysBehind }) => staysBehind)
  .map(({ accountLabel, staysBehind }) => `${staysBehind} other ${staysBehind === 1 ? "file" : "files"} of account ` +
    `${accountLabel} ${staysBehind === 1 ? "stays" : "stay"} only there, because the shared folder has ` +
    `${staysBehind === 1 ? "a different one by that name" : "different ones by those names"}. No conversation is among them.`);

const providerLabel = (providerId) => PROVIDERS[providerId]?.label ?? providerId;

/** Why a backend that says nothing of its accounts' conversations can't move
 * one: it predates sharing them, and refuses the switch. */
export function sharingUnsupported({ providerId, profiles, backend }) {
  if (!PROVIDERS[providerId]?.accountsThroughDure || profiles.every(({ keptFolder }) => keptFolder !== undefined)) return null;
  return { code: "account_switch_backend_outdated", message: `This backend keeps each ${providerLabel(providerId)} ` +
    `conversation on the account it started on. ${backendUpdateAdvice(backend?.profile)}.` };
}

/** Whether sharing parked a switch whose source had stopped, by its
 * `targetFailure`: the kind, then the code in brackets. */
export const sharingParked = (targetFailure = "") => isSharingRefusal(/\((\w+)\)$/.exec(targetFailure)?.[1]);
