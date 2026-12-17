import { randomUUID } from "node:crypto";
import { requestAppControl } from "./app-control-client.mjs";
import { INVALID_STRUCTURED_PROJECTION, listedChatConversation } from "./client-registry.mjs";
import {
  OUTCOME_UNKNOWN, SendFailure, invalidSendArguments, sendFailureOf, sendTargetUnavailable,
} from "./send-failure.mjs";
import { sessionExitedError } from "./send-target-session.mjs";

/** The app's refusal of chat input to a provider that exited, and that no
 * Resume relaunched, before any input intent exists. The app reports it as
 * the error message. */
const PROVIDER_EXITED = "agent_chat_provider_exited";

/** The registry selects a conversation; the owning frontend revalidates it.
 * Submitted input targets that conversation; only drafts require a pane.
 * A lost or mismatched receipt is never retried automatically, and nor is
 * any other failure of the app's request, whose outcome the app does not
 * state. A provider that exited refuses as an exited registry Session, which
 * wrote nothing. */
export async function sendStructuredAgentInput({
  agent, text, enter, windowLabel, idempotencyKey = randomUUID(), descriptor,
}) {
  const profile = listedChatConversation(agent);
  if (!profile) throw sendTargetUnavailable(INVALID_STRUCTURED_PROJECTION);
  if (typeof idempotencyKey !== "string" || !/^[A-Za-z0-9_.-]{1,128}$/.test(idempotencyKey)) {
    throw invalidSendArguments("--idempotency-key must contain 1–128 letters, digits, dots, underscores or hyphens.");
  }
  const submit = enter !== false;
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
      throw new SendFailure("dure_send_receipt_invalid",
        "Invalid structured input receipt; delivery is uncertain and was not retried.", { deliveryState: OUTCOME_UNKNOWN });
    }
    return input;
  } catch (error) {
    if (error?.message === PROVIDER_EXITED) throw sessionExitedError(agent.sessionId);
    const failure = sendFailureOf(error);
    throw new SendFailure(failure.code, `${failure.message} (idempotency key: ${idempotencyKey})`,
      { deliveryState: OUTCOME_UNKNOWN, cause: error });
  }
}
