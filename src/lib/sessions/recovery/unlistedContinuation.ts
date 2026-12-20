import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import type { HmuxConversationWriter } from "@/lib/ipc/hmuxContracts";
import { readSessionAgentId } from "@/lib/ipc/dureSessionAgents";
import type { Agent } from "@/types";

const dependencies = { readSessionAgentId, list: listUnlistedAgent };

/** Finds whose live session holds `ended`'s conversation and lists that Agent,
 * without opening a pane, adding a project or starting anything: one that an
 * older CLI, or another app, started. The backend's own runtime record has to
 * say the same session and conversation as Hmux. Returns whether the holder is
 * accounted for: listed now, or `ended` itself on a session of its own. */
export async function listContinuingAgent(
	ended: Agent,
	conversationId: string,
	writer: HmuxConversationWriter,
	{ readSessionAgentId, list } = dependencies,
): Promise<boolean> {
	const agentId = await readSessionAgentId(writer.sessionId, writer.workspaceId);
	if (!agentId) return false;
	if (agentId === ended.id) return true;
	// The conversation's own name moves to this Agent once its Host proves
	// that it continues it.
	return list(agentId, {
		accepts: (runtime) =>
			runtime.interactionProfile === "native_cli" &&
			runtime.sessionId === writer.sessionId &&
			runtime.providerId === ended.provider &&
			runtime.providerConversationRef === conversationId,
		before: ended,
	});
}
