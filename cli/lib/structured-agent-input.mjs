import { randomUUID } from "node:crypto";
import { requestAppControl } from "./app-control-client.mjs";
import { INVALID_STRUCTURED_PROJECTION, listedChatConversation } from "./client-registry.mjs";
import {
  OUTCOME_UNKNOWN, SendFailure, requireChatInputKey, sendFailureOf, sendTargetUnavailable,
} from "./send-failure.mjs";

/** Only drafts belong to an app window. A submitted message goes to the
 * conversation directly, and a bare Enter cannot submit a Chat draft. */
export async function sendStructuredAgentInput({
  agent, text, enter, windowLabel, idempotencyKey = randomUUID(), descriptor,
}) {
  const profile = listedChatConversation(agent);
  if (!profile) throw sendTargetUnavailable(INVALID_STRUCTURED_PROJECTION);
  requireChatInputKey(idempotencyKey);
  if (enter !== false) {
    throw sendTargetUnavailable("To submit a Chat draft, review it in the app and choose Send. Nothing was sent.");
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
        text, enter: false, idempotencyKey,
        ...(windowLabel !== undefined ? { windowLabel } : {}),
      },
    });
    const input = response.input;
    if (input?.agentId !== agent.id ||
        typeof input.panelId !== "string" || !input.panelId || input.panelId.length > 512 ||
        input?.sessionId !== profile.interactionSessionId || input?.enter !== false ||
        input?.byteLength !== Buffer.byteLength(text, "utf8") ||
        input?.receipt?.kind !== "structured_chat" ||
        input.receipt.delivery !== "drafted") {
      throw new SendFailure("dure_send_receipt_invalid",
        "Invalid structured input receipt; delivery is uncertain and was not retried.", { deliveryState: OUTCOME_UNKNOWN });
    }
    return input;
  } catch (error) {
    const failure = sendFailureOf(error);
    throw new SendFailure(failure.code, `${failure.message} (idempotency key: ${idempotencyKey})`,
      { deliveryState: OUTCOME_UNKNOWN, cause: error });
  }
}
