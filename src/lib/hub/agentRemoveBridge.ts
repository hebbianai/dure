/**
 * Closing on this desktop what a paired phone removed.
 *
 * The backend already removed the agent when it asks. This runs the desktop's
 * own Remove (`removeAgentWithResources`), which finds the recorded removal
 * and closes the row and the panes. An agent this desktop does not show has
 * nothing to close.
 */

import { removeAgentWithResources } from "@/lib/agents/resourceLifecycle";
import type {
	HubAgentRemoveDispatch,
	HubAgentRemoveReply,
} from "@/lib/hub/agentRemoveWire";
import { errorMessage } from "@/lib/payloadGuards";
import { useStore } from "@/store";

async function closed({
	agent_id: agentId,
}: HubAgentRemoveDispatch): Promise<HubAgentRemoveReply> {
	if (!useStore.getState().agents.some(({ id }) => id === agentId)) {
		return {
			removed: false,
			code: "agent_unknown",
			detail: "This desktop shows no such agent",
		};
	}
	try {
		await removeAgentWithResources(agentId);
	} catch (error) {
		return {
			removed: false,
			code: "remove_failed",
			detail: errorMessage(error),
		};
	}
	return { removed: true };
}

/** One removal the backend made for a phone: close it here, then report. */
export async function answerHubAgentRemove(
	dispatch: HubAgentRemoveDispatch,
	report: (requestId: string, reply: HubAgentRemoveReply) => Promise<unknown>,
): Promise<void> {
	await report(dispatch.request_id, await closed(dispatch));
}
