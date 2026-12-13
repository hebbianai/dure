import { randomUUID } from "node:crypto";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { ChatInputError, sendChatInput } from "./chat-input.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { inspectAgentRuntime } from "./run-agent-selection.mjs";
import { collectSessionQuery } from "./session-query.mjs";

// `dure send` to a target the app's Agent list does not name: an Agent ID or
// an exact Session, on a backend that runs without the app or for an Agent
// the app does not list. The backend says what the target is. A Chat agent,
// named by its Agent ID or by the Session its Chat runtime runs in, takes the
// text through its conversation (chat-input.mjs): that runtime's terminal
// does not feed the conversation, so nothing is ever written there. Any other
// target is an exact managed Session, written to as before.

const refusal = (code, message) => new ChatInputError(code, message);

const CAPABILITY_MISSING = new Set(["backend_transport_capability_missing", "backend_transport_profile_capability_missing"]);

/** The Agent whose conversation `target` reaches, or null when it is not a
 * Chat agent or its Chat runtime's Session. */
async function chatAgentOf(target, workspaceId, scope) {
  if (!isDureDomainIdV1(target)) return null;
  const unreadable = (error) => refusal("dure_send_target_unreadable",
    `Could not ask the backend what ${target} is (${error?.code ?? "request_failed"}). Nothing was sent.`);
  const { observation, error } = await inspectAgentRuntime(scope, target);
  // A backend that cannot read Agent runtimes runs no Chat agents to find.
  if (CAPABILITY_MISSING.has(error?.code)) return null;
  if (error) throw unreadable(error);
  if (observation.state !== "unmanaged") {
    return observation.state === "stable" &&
      observation.receipt.authority?.interactionProfile === "structured_protocol" ? target : null;
  }
  // The backend's own row of the Session names the Chat runtime that runs
  // there (`chatRuntime`). A Session the backend answers it cannot show is
  // left to the exact Session lookup, which says why.
  const shown = await collectSessionQuery({
    action: "show", sessionId: target, workspaceId, backend: scope.backend, requestBackend: scope.requestBackend,
  });
  if (shown.kind === "dure.sessions.show") return shown.session.chatRuntime?.agentId ?? null;
  if (shown.error?.code === "backend_transport_remote_error" || CAPABILITY_MISSING.has(shown.error?.code)) return null;
  throw unreadable(shown.error);
}

/** The Chat agent's receipt, or the refusal that sent nothing or left the
 * outcome unknown. */
async function sendToChatAgent(target, text, opts, scope) {
  const agentId = await chatAgentOf(target, opts.workspace, scope);
  if (!agentId) return null;
  for (const [used, flag, reason] of [
    [!opts.enter, "--no-enter", "edits a chat draft in the app"],
    [opts.windowLabel !== undefined, "--window-label", "selects an app window"],
  ]) {
    if (used) {
      throw refusal("dure_send_chat_option_unsupported",
        `${flag} ${reason}; ${agentId} takes this message through its conversation on the backend. Nothing was sent.`);
    }
  }
  const input = await sendChatInput({
    agentId, text, idempotencyKey: opts.idempotencyKey ?? randomUUID(), ...scope,
  });
  return { agent: { id: agentId, name: agentId }, input };
}

/**
 * Sends `text` to `target`: `{ agent, input }` for the receipt, or
 * `{ refusal }` when a Chat agent's message was not sent or its outcome is
 * unknown. Without a usable backend there is no Chat runtime to find, so the
 * target is an exact Session as before, written by `sendExactSession`.
 */
export async function sendToUnlistedTarget(target, text, opts, {
  backend, requestBackend = performBackendProfileRequest, sendExactSession,
}) {
  if (backend?.profile && !backend.error) {
    try {
      const sent = await sendToChatAgent(target, text, opts, { backend, requestBackend });
      if (sent) return sent;
    } catch (error) {
      if (error instanceof ChatInputError) return { refusal: error.message };
      throw error;
    }
  }
  return { agent: { name: target }, input: await sendExactSession(target, text, opts) };
}
