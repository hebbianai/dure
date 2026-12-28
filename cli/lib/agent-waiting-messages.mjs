// The client side of the messages in a backend's `agent_runtime.load.v1`:
// how many wait behind an Agent's handover, and how many may not have arrived
// (#4782). Their text stays with the backend; only the app shows it.
import { performBackendProfileRequest } from "./backend-transport.mjs";

const CAPABILITY = "agent_runtime.load.v1";
const count = (value) => Number.isSafeInteger(value) && value > 0 ? value : 0;

/** The report's `waitingMessages`, the counts, or nothing when there are none
 * or the backend cannot say, as one that predates them. */
export async function readWaitingMessages(backend, agentId, {
  requestBackend = performBackendProfileRequest,
} = {}) {
  const profile = backend?.profile;
  if (!profile || backend.error || !profile.expected?.capabilities?.includes(CAPABILITY)) return {};
  try {
    const response = await requestBackend(profile, {
      operation: CAPABILITY,
      body: { schemaVersion: 1, agentId, dayStartMs: new Date().setHours(0, 0, 0, 0) },
      requiredCapabilities: [CAPABILITY],
    }, backend.transportOptions);
    const messages = response?.result?.load?.messages;
    const waiting = count(messages?.waiting);
    const unconfirmed = count(messages?.unconfirmed?.count);
    if (!waiting && !unconfirmed) return {};
    return { waitingMessages: {
      ...(waiting && { waiting }),
      ...(unconfirmed && { unconfirmed: { count: unconfirmed,
        state: messages.unconfirmed.state === "other_conversation" ? "other_conversation" : "uncertain" } }),
    } };
  } catch {
    return {};
  }
}

/** The lines `dure runs show` prints for them. */
export function formatWaitingMessages(messages) {
  if (!messages) return [];
  const { waiting, unconfirmed } = messages;
  return [
    ...(waiting ? [`Messages: ${waiting} ${waiting === 1 ? "is" : "are"} waiting for this Agent.`] : []),
    // The state is the first one's: the others can differ.
    ...(unconfirmed ? [`Messages: ${unconfirmed.count === 1 ? "1" : `${unconfirmed.count} need a person. The first one`} ${
      unconfirmed.state === "other_conversation" ? "for the earlier conversation wasn't sent" : "may not have arrived"
    }. Read, send or hide ${unconfirmed.count === 1 ? "it" : "them"} above the message box in Dure.`] : []),
  ];
}
