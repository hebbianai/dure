import { isDureProviderConversationRefV1 } from "./protocol-identity.mjs";
import { PROVIDERS } from "./provider-catalog.mjs";
import { exactKeys } from "./wire-validation.mjs";

export const CONVERSATION_FORK_CAPABILITY = "agent_spawn.conversation_fork.v1";

const UUID = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;

/** A preview names the source alone. The plan also fixes the child ID
 * for providers that take one. Neither is a request to resume the source. */
export function validConversationFork(request, interaction, planned = true) {
  const fork = request.providerConversationFork;
  if (fork === undefined) return true;
  const strategy = PROVIDERS[request.providerId]?.conversationFork;
  const named = planned && strategy === "native_fork";
  return strategy !== undefined && interaction === "native_cli" &&
    request.interactionPreference === "native_cli" && request.worktree?.kind === "dedicated" &&
    request.providerConversationRef == null &&
    exactKeys(fork, named ? ["sourceConversationRef", "conversationRef"] : ["sourceConversationRef"]) &&
    isDureProviderConversationRefV1(fork.sourceConversationRef) && !fork.sourceConversationRef.startsWith("-") &&
    !fork.sourceConversationRef.includes("/") &&
    (request.providerId !== "grok" || UUID.test(fork.sourceConversationRef)) &&
    (!named || (typeof fork.conversationRef === "string" && UUID.test(fork.conversationRef) &&
      fork.conversationRef !== fork.sourceConversationRef));
}

export function sameConversationFork(fork, other) {
  return fork === undefined ? other === undefined :
    exactKeys(other, Object.keys(fork)) && other.sourceConversationRef === fork.sourceConversationRef &&
    other.conversationRef === fork.conversationRef;
}
