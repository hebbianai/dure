/**
 * The one command that removes an agent on a paired computer (`RemoveAgentV1`),
 * and its answer. Only `approvalAnswers.ts` calls it, past the owner check.
 */

import type { HubAgentRemoveRefusal } from "@/lib/hub/agentRemoveWire";
import { invoke } from "@tauri-apps/api/core";

export interface AgentRemoveOutcome {
	removed: boolean;
	detail: string | null;
	code: HubAgentRemoveRefusal | null;
}

export const agentRemoveCommands = {
	/** `actionId` names one press. A retry repeats it, and removes once. */
	hubRemoveAgent: (hubId: string, agentId: string, actionId: string) =>
		invoke<AgentRemoveOutcome>("hub_remove_agent", { id: hubId, input: { agentId, actionId } }),
};
