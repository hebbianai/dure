// How one input to an agent's conversation settles at a turn boundary. A
// sender reads the conversation, then writes the input as a new turn while
// none runs or as a steer into the running one. A turn can start or end
// between that read and the write, and the conversation refuses the write.
// The input then goes into the conversation's queue, which starts the next
// turn: the rule the backend's own input to an agent follows (dure-app
// `AgentConversationApi::deliver_input`). `dure send` without the app
// (cli/lib/chat-input.mjs) and the desktop chat's senders
// (AgentChatSubmissionController) read it from here; the phone's hub reads
// its Rust twin (crates/dure-app/phone-hub/src/agent_chat_delivery.rs). Both
// are held to crates/dure-app/testdata/agent-input-delivery-v1.json.

/** Refusals after which the conversation queues the input instead, when it
 * kept nothing of the write (or, on an older backend, only the steer it
 * refused): the provider has no mid-turn channel, it exited and the backend
 * starts it again for queued input, or the turn the write was aimed at
 * changed (one started, or the running one ended). */
const QUEUE_AFTER = new Set(["agent_conversation_steer_unsupported", "agent_conversation_runtime_unavailable",
  "agent_conversation_conflict"]);

/** Refusals of a new turn or a steer that may come after the conversation
 * recorded it: a conflict mostly comes before, but can come after the
 * provider took the input, and the provider's own refusal is recorded. What
 * the conversation keeps under the input's ID then says what became of it. */
const MAY_FOLLOW_RECORD = new Set(["agent_conversation_conflict", "agent_conversation_provider_failed"]);

const QUEUED = new Set(["queued", "dispatched"]);

/** Where `agent_conversation.deliver_input` says one input went, as its
 * sender reports it. Any other word is no delivery. This stays after 0.4.0,
 * when the rule above goes. */
export const DELIVERED = { started: "sent", steered: "steered", queued: "queued", relaunching: "queued" };

/** Whether `settleAgentInput` acts on a write the backend refused with `code`. */
export function isTurnBoundaryRefusal(code) {
  return QUEUE_AFTER.has(code) || MAY_FOLLOW_RECORD.has(code);
}

/** What the conversation's record of one input says became of it. `sent`
 * names the input: the client message ID it was written under, and the turn
 * ID it starts when it starts one (none for a steer). A turn the provider has
 * not confirmed is not reported as delivered. */
export function agentInputOutcome(input, sent) {
  const intent = input?.intent;
  if (intent?.clientMessageId !== sent.clientMessageId) return { uncertain: true };
  if (input.kind === "queued") return QUEUED.has(input.state) ? { delivery: "queued" } : { uncertain: true };
  if (input.state === "failed") return { failed: true, steered: intent.turnId !== sent.turnId };
  if (input.state !== "accepted") return { uncertain: true };
  return { delivery: intent.turnId === sent.turnId ? "sent" : "steered" };
}

/** Whether the conversation queues the input instead: it kept nothing of a
 * write refused for a reason in QUEUE_AFTER, or kept it only as a steer its
 * provider refused, which stays in the timeline without reaching the agent. */
function queuesInstead(outcome) {
  return QUEUE_AFTER.has(outcome.refused) || (outcome.failed === true && outcome.steered === true);
}

/**
 * The outcome of one input after its new turn or steer: `outcome` of that
 * write, or of an earlier send of the same input. After a refusal that may
 * follow a record, `kept()` reads what the conversation keeps under the
 * input's ID (null when nothing); that is the outcome when there is one, so
 * nothing is delivered twice. Input the conversation did not take is
 * written to its queue by `enqueue()`. A refused steer may be recorded under
 * its ID, so its queued copy takes IDs of its own; a new turn the
 * conversation kept nothing of may be queued as the same input.
 */
export async function settleAgentInput(outcome, { kept, enqueue }) {
  const settled = MAY_FOLLOW_RECORD.has(outcome.refused) ? (await kept()) ?? outcome : outcome;
  return queuesInstead(settled) ? enqueue() : settled;
}
