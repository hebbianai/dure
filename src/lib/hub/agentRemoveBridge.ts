/**
 * Applying an agent removal request from a paired phone on this desktop.
 *
 * Uses `removeAgentWithResources` — the same owner the desktop's own menus
 * call — so open panes and sidebar registrations are torn down cleanly while
 * preserving workspaces, worktrees and conversation history.
 */

import { removeAgentWithResources } from "@/lib/agents/resourceLifecycle";
import type {
	HubAgentRemoveDispatch,
	HubAgentRemoveReply,
} from "@/lib/hub/agentRemoveWire";
import { errorMessage } from "@/lib/payloadGuards";
import { useStore } from "@/store";

async function removed({
	agent_id: agentId,
}: HubAgentRemoveDispatch): Promise<HubAgentRemoveReply> {
	const agent = useStore.getState().agents.find(({ id }) => id === agentId);
	if (!agent) {
		return {
			removed: false,
			code: "agent_unknown",
			detail: "This computer has no such agent",
		};
	}
	try {
		await removeAgentWithResources(agent.id);
	} catch (error) {
		const message = errorMessage(error);
		const code = message.includes("source_retained")
			? "source_retained"
			: "remove_failed";
		return { removed: false, code, detail: message };
	}
	return { removed: true };
}

/** One phone request: remove the agent through the desktop's owner, then report. */
export async function answerHubAgentRemove(
	dispatch: HubAgentRemoveDispatch,
	report: (requestId: string, reply: HubAgentRemoveReply) => Promise<unknown>,
): Promise<void> {
	await report(dispatch.request_id, await removed(dispatch));
}
