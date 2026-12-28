import type { AgentChatContext } from "./agentChatTimelineWire";
import { invoke } from "./invokeCommand";
import type { AgentChatTarget, AgentChatTimelineAnswer } from "./ipc";

export type AgentChatContextAnswer = AgentChatContext | { code: NonNullable<AgentChatTimelineAnswer["code"]> };

export const chatContextCommands = {
  /** Details asks for counts without marking the conversation read. */
  read: (hubId: string, target: AgentChatTarget) =>
    invoke<AgentChatContextAnswer>("hub_agent_chat_context", { id: hubId, input: target }),
};
