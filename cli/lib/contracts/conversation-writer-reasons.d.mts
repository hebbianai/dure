export declare const CONVERSATION_WRITER_REASONS: readonly string[];
export function heldWake(sessionId: unknown): {
  code: "hmux_managed_conversation_writer_conflict";
  sessionId: string;
  message: string;
} | undefined;
