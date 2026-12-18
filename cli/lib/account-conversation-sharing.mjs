// What a switch does to the folders of a provider that finds a conversation by
// the account folder it runs on (#2046): to keep the conversation, both
// accounts share the person's. An account with conversations of its own is
// changed by the first switch that needs it, and only when the person agreed.
import { PROVIDERS } from "./contracts/provider-catalog.mjs";

/** The flag that agrees to it. Confirming the restart never does. */
export const SHARE_CONVERSATIONS_FLAG = "--share-conversations";
/** The backend's refusal of a switch nobody agreed to share for. */
export const SHARING_NOT_AGREED = "account_switch_shares_conversations";

/** The accounts this switch changes, each with the folder that keeps its own
 * conversations. `sourceAccount` is the account ID the Agent runs on, null for
 * the provider's own login. A stopped Agent's is undefined, since the backend
 * doesn't say it: any of the others may be it, so each is listed as possible. */
export function accountsToShare({ profiles, sourceAccount, target, labelOf }) {
  return profiles.filter(({ keptFolder, referenceId }) => keptFolder &&
    (referenceId === target || sourceAccount === undefined || referenceId === sourceAccount))
    .map((profile) => ({ account: profile.referenceId, accountLabel: labelOf(profile), keptFolder: profile.keptFolder,
      ...(profile.referenceId !== target && sourceAccount === undefined ? { possible: true } : {}) }));
}

/** What the person agrees to with the flag. */
export function sharingLines({ providerId, sharesConversations = [] }) {
  if (sharesConversations.length === 0) return [];
  const provider = PROVIDERS[providerId]?.label ?? providerId;
  const certain = sharesConversations.filter(({ possible }) => !possible);
  const possible = sharesConversations.filter(({ possible: maybe }) => maybe);
  const names = (accounts) => accounts.map(({ accountLabel }) => accountLabel).join(", ");
  return [
    ...(certain.length ? [`To keep the conversation, account ${names(certain)} will share its conversations: from then on ` +
      `they are listed together with those of your other ${provider} accounts, also in ${provider} outside Dure.`] : []),
    ...(possible.length ? [`The same goes for the account this stopped Agent last ran on, if it is ${names(possible)}.`] : []),
    "Its sign-in stays its own. The old folders stay as they were:",
    ...sharesConversations.map(({ accountLabel, keptFolder }) => `  ${accountLabel}: ${keptFolder}`),
  ];
}
