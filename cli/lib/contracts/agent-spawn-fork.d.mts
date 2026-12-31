export const CONVERSATION_FORK_CAPABILITY: "agent_spawn.conversation_fork.v1";
export function validConversationFork(request: Record<string, unknown>, interaction: unknown, planned?: boolean): boolean;
export function sameConversationFork(fork: unknown, other: unknown): boolean;
