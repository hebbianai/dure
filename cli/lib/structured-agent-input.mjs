import { randomUUID } from "node:crypto";
import { sendAgentConversationInput } from "./agent-conversation-input.mjs";
import { isAppUnreached, requestAppControl } from "./app-control-client.mjs";
import { agentDisplayName } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { sessionExitedError } from "./send-target-exited.mjs";

/** The app's refusal of chat input to a provider that exited, and that no
 * Resume relaunched, before any input intent exists. The app reports it as
 * the error message. */
const PROVIDER_EXITED = "agent_chat_provider_exited";

/** The registry selects a conversation; the owning frontend revalidates it.
 * Submitted input targets that conversation; only drafts require a pane.
 * A lost or mismatched receipt is never retried automatically. A provider
 * that exited refuses as an exited registry Session, which wrote nothing. */
async function sendThroughApp({ agent, profile, text, submit, windowLabel, idempotencyKey, descriptor }) {
  if (!/^[A-Za-z0-9_.-]{1,128}$/.test(idempotencyKey)) {
    throw new Error("--idempotency-key must contain 1–128 letters, digits, dots, underscores or hyphens.");
  }
  try {
    const response = await requestAppControl({
      descriptor, path: "/agent/input",
      body: {
        name: agent.id, sessionId: agent.sessionId,
        expectedInteractionProfile: {
          schemaVersion: 1, kind: "structured_protocol",
          backendProfileId: profile.backendProfileId,
          interactionSessionId: profile.interactionSessionId,
        },
        text, enter: submit, idempotencyKey,
        ...(windowLabel !== undefined ? { windowLabel } : {}),
      },
    });
    const input = response.input;
    if (input?.agentId !== agent.id ||
        (!submit && (typeof input?.panelId !== "string" || !input.panelId || input.panelId.length > 512)) ||
        input?.sessionId !== profile.interactionSessionId || input?.enter !== submit ||
        input?.byteLength !== Buffer.byteLength(text, "utf8") + Number(submit) ||
        input?.receipt?.kind !== "structured_chat" ||
        !(submit ? ["sent", "steered", "queued"] : ["drafted"]).includes(input.receipt.delivery)) {
      throw new Error("Invalid structured input receipt; delivery is uncertain and was not retried.");
    }
    return input;
  } catch (error) {
    if (error?.message === PROVIDER_EXITED) throw sessionExitedError(agent.sessionId);
    throw new Error(`${error instanceof Error ? error.message : String(error)} (idempotency key: ${idempotencyKey})`, { cause: error });
  }
}

/** Chat input from `dure send`. The running app whose Agent list
 * (`registry`) holds the Agent takes it, since its composer owns drafts and
 * the window's chat session. Submitted input that no app takes goes straight
 * to the Agent's conversation on its backend (agent-conversation-input.mjs),
 * so a chat Agent is reachable on a computer without the app. A draft, an
 * app window and a reused input key exist only in the app. */
export async function sendStructuredAgentInput({
  agent, text, enter, windowLabel, idempotencyKey, descriptor, registry, resolveBackend, requestBackend,
}) {
  const profile = agent.interactionProfile;
  if (!profile || profile.schemaVersion !== 1 || profile.kind !== "structured_protocol" ||
      !isDureDomainIdV1(profile.backendProfileId) || !isDureDomainIdV1(profile.interactionSessionId)) {
    throw new Error("The structured interaction projection is invalid; refresh the selected agent.");
  }
  const submit = enter !== false;
  const appOnly = [[!submit, "--no-enter"], [windowLabel !== undefined, "--window-label"],
    [idempotencyKey !== undefined, "--idempotency-key"]].filter(([used]) => used).map(([, flag]) => flag);
  if (registry?.agents?.some((listed) => listed.id === agent.id)) {
    try {
      return await sendThroughApp({ agent, profile, text, submit, windowLabel, descriptor,
        idempotencyKey: idempotencyKey ?? randomUUID() });
    } catch (error) {
      if (appOnly.length || !isAppUnreached(error.cause)) throw error;
    }
  } else if (appOnly.length) {
    throw new Error(`${appOnly.join(", ")} ${appOnly.length === 1 ? "needs" : "need"} the Dure app, whose Agent ` +
      `list does not hold ${agentDisplayName(agent)}. Nothing was sent.`);
  }
  return sendAgentConversationInput({ agent, text, requestBackend,
    backend: await resolveBackend(profile.backendProfileId) });
}
