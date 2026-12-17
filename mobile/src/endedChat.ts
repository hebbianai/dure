/**
 * An ended agent's last conversation (#844), as pure logic: what one answer
 * of the computer makes the read-only chat show. The answer is read the way
 * the session's Chat tab reads it (`applyTranscriptAnswer`); what differs is
 * what the chat says when it shows no message. Nothing here asks again by
 * itself, so no line says Dure will try again.
 */

import { applyTranscriptAnswer, type ChatTranscript, chatLines } from "./chat";
import type { ConversationTranscriptAnswer } from "./ipc";

export type EndedRead =
  | { readonly kind: "shown"; readonly transcript: ChatTranscript; readonly changed: boolean }
  /** There is nothing to show: the computer recorded no conversation for
   * the agent, its history is gone, or it holds no message or tool call. */
  | { readonly kind: "none" }
  /** The computer no longer lists the session. */
  | { readonly kind: "gone" }
  /** The conversation could not be read now; the person may ask again. */
  | { readonly kind: "unread" };

/** What `answer` shows, after `previous` was shown. */
export function endedRead(
  previous: ChatTranscript | undefined,
  answer: ConversationTranscriptAnswer,
): EndedRead {
  const step = applyTranscriptAnswer(previous, answer);
  switch (step.kind) {
    case "show":
      return chatLines(step.transcript).length === 0
        ? { kind: "none" }
        : { kind: "shown", transcript: step.transcript, changed: step.changed };
    case "wait":
      if (step.wait === "conversation_unknown" || step.wait === "transcript_unavailable") return { kind: "none" };
      return step.wait === "session_not_found" ? { kind: "gone" } : { kind: "unread" };
    default:
      return { kind: "unread" };
  }
}

/** The line each read that shows no message says, as a locale key. */
export const ENDED_LINE: Record<Exclude<EndedRead["kind"], "shown">, string> = {
  none: "chat.ended.none",
  gone: "chat.wait.sessionNotFound",
  unread: "chat.ended.unread",
};
