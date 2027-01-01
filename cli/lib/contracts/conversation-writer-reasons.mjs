import { dureCommandLine } from "../dure-command-line.mjs";
import { isDureBackendProfileIdV1, isDureDomainIdV1, isHmuxOpaqueId } from "./protocol-identity.mjs";

/** Every `reasonCode` the backend gives on `agent_runtime_source_retained`
 * when a switch kept its session because another session holds the
 * conversation (#2880): Hmux lets one session write a conversation, so the
 * switch's new session could not start. Both a holder Hmux confirmed and one
 * whose release the backend could not see give it. The CLI and the app word
 * each one, and a Rust test reads this file. */
export const CONVERSATION_WRITER_REASONS = Object.freeze([
  "hmux_managed_conversation_writer_conflict",
]);

/** A backend's named Agent, safe to display on one line. */
export function isConversationAgent(value) {
  const { agentId, name } = value ?? {};
  return isDureDomainIdV1(agentId) && typeof name === "string" && name.length <= 160 &&
    name.trim() !== "" && !/[\p{Cc}\u2028-\u202e\u2066-\u2069]/u.test(name);
}

/** The same hold on a wake, whether reported by inspection or a refusal.
 * An older backend reports only a session. Keep it for details, never as a stop selector. */
export function heldWake(value, backendId, selectsHolder) {
  const { conversationHolderSessionId: sessionId, conversationHolder: holder, agentId } = value ?? {};
  if (!isHmuxOpaqueId(sessionId)) return undefined;
  const [code] = CONVERSATION_WRITER_REASONS;
  if (!isConversationAgent(holder) || holder.agentId === agentId) {
    return { code, sessionId, message: "Another session is using this conversation. This agent continues once it stops." };
  }
  const { name } = holder;
  const backend = isDureBackendProfileIdV1(backendId) ? ["--backend", backendId] : [];
  // A display name can itself be another Agent's ID. Only suggest it
  // where the client's own selector finds this Agent alone.
  const selector = name !== agentId && selectsHolder?.(holder) ? name : holder.agentId;
  const stop = selector.startsWith("-") || selector === "help"
    ? ["stop", ...backend, "--", selector] : ["stop", selector, ...backend];
  return { code, sessionId, holder: { agentId: holder.agentId, name },
    message: `${name} is using this conversation. This agent continues once ${name} stops.\nStop: ${dureCommandLine(stop)}` };
}
