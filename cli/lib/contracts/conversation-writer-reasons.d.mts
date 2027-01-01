export declare const CONVERSATION_WRITER_REASONS: readonly string[];
export interface ConversationAgent {
  readonly agentId: string;
  readonly name: string;
}
export function isConversationAgent(value: unknown): value is ConversationAgent;
export function heldWake(value: unknown, backendId?: string, selectsHolder?: (holder: ConversationAgent) => boolean): {
  code: "hmux_managed_conversation_writer_conflict";
  sessionId: string;
  holder?: ConversationAgent;
  message: string;
} | undefined;
