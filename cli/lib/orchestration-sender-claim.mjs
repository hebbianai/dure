import { callerSession } from "./contracts/caller-session.mjs";
import { orchestrationEndpointAdvertises } from "./orchestration-backend-transport.mjs";

// Methods whose backend records who sent them from the sending process's own
// Session, and the capability that says it reads that claim. A backend without
// it refuses the field, so it is sent none.
const SENDER_CLAIM_CAPABILITIES = Object.freeze({
  "interaction.answer": "orchestration.interaction.answer_sender_v1",
});

/** `request` naming this process's Session as its sender, for a backend that
 * records it. The backend resolves the Session to its Agent, so the worker it
 * reaches can be told who sent it, such as the lead whose answer unsent text
 * holds back. Like a tracked message's sender it is a claim, not an
 * authenticated identity. The author's body cannot name it: the method's
 * schema has no such field. */
export function withSenderClaim(request, endpoint, environment = process.env) {
  const capability = Object.hasOwn(SENDER_CLAIM_CAPABILITIES, request.method)
    ? SENDER_CLAIM_CAPABILITIES[request.method]
    : undefined;
  const session = capability && callerSession(environment);
  if (!session || !orchestrationEndpointAdvertises(endpoint, capability, environment)) return request;
  return Object.freeze({ ...request, body: { ...request.body, sender: { session } } });
}
