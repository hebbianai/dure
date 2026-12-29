import type { AgentPromptAnswer } from "./agentPromptCommands";
import type { SentPrompt } from "./chat";
import type { DeliveryResult, QueuedPrompt } from "./chatQueue";

export interface Flight {
  readonly prompt: QueuedPrompt;
  readonly sent: SentPrompt;
  readonly result: Promise<DeliveryResult>;
  /** Earlier receipts for these words carried into the new transcript. */
  readonly heldBefore?: number;
}

/** A delivery outlives the chat that started it. Only the current owner of
 * the promise may settle it, including after reopening or changing session. */
const flights = new Map<string, Flight>();

export function chatDelivery(key: string, settle: (flight: Flight, result: DeliveryResult) => void) {
  function follow(flight: Flight) {
    flights.set(key, flight);
    void flight.result.then((result) => {
      if (flights.get(key) !== flight) return;
      flights.delete(key);
      settle(flight, result);
    });
  }

  return {
    pending: () => flights.get(key),
    start(prompt: QueuedPrompt, sent: SentPrompt, answer: Promise<AgentPromptAnswer>) {
      follow({
        prompt, sent,
        result: answer.then(
          (answer): DeliveryResult => ({ kind: "answer", answer }),
          (error): DeliveryResult => ({ kind: "error", error }),
        ),
      });
    },
    adopt(from = key, held?: readonly string[], flight = flights.get(from)) {
      if (!flight) return;
      if (flights.get(from) === flight) flights.delete(from);
      // A new terminal has its own conversation and turn count. The first
      // matching message there settles this bubble, even before the reply.
      const { text, pictures, whileWorking } = flight.sent;
      follow(held
        ? {
            ...flight, heldBefore: held.filter((word) => word === text).length,
            sent: { text, pictures, whileWorking, matchesAtSend: 0 },
          }
        : { ...flight });
      return flight.prompt;
    },
  };
}
