import { countQueuedMessages } from "../../../cli/lib/contracts/agent-removal.mjs";
import type { AgentRemovalPlan } from "@/lib/agents/agentRemovalRuntime";
import { chatDraftHasContent } from "@/lib/agents/chat/workMessageDraft";
import { listOf, t } from "@/lib/i18n";
import { createDureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export interface AgentRemovalChat {
	readonly queued: number | null;
	readonly draft: boolean;
	readonly keepWorktree: boolean;
}

function conversationHeld(runtime: DureAgentRuntimeInspectResultV1): boolean {
	return runtime.state === "transitioning" && !!runtime.conversationHolderSessionId;
}

/** Worktree removal stops other Agents first. Check the remaining Chats on
 * their original routes before we could stop a holder or delete its files. */
export async function worktreeHasConversationHolder(plans: readonly AgentRemovalPlan[]) {
	for (const { agent, stopAuthority } of plans) {
		if (!agent.interactionProfile || stopAuthority.kind !== "backend") continue;
		const { client, routeAuthority } = stopAuthority.target;
		if (conversationHeld(await client.inspectExact(agent.id, routeAuthority))) return true;
	}
	return false;
}

/** Read without opening a Chat or waking its session. The backend owns the
 * queue, while this device can also have a draft for the Agent. */
export async function readAgentRemovalChat(agent: Agent): Promise<AgentRemovalChat | undefined> {
	if (!agent.interactionProfile) return undefined;
	const { backendProfileId: profileId, interactionSessionId } = agent.interactionProfile;
	const runtime = await createDureAgentRuntimeClient({ profileId })
		.inspect(agent.id)
		.catch(() => null);
	const conversation = createDureAgentConversationClient({ profileId });
	const queued = runtime && await countQueuedMessages(
		(afterSequence) => conversation.readQueue(
			{ schemaVersion: 1, interactionSessionId, afterSequence }, runtime.routeAuthority,
		),
		interactionSessionId,
	);
	const drafts = useStore.getState().chatDrafts[agent.id];
	return {
		queued,
		draft: Object.values(drafts ?? {}).some(chatDraftHasContent),
		keepWorktree: !runtime || conversationHeld(runtime),
	};
}

export function agentRemovalChatWarning({ queued, draft }: AgentRemovalChat): string | undefined {
	const items: string[] = [];
	if (queued === null) items.push(t("agents.remove.unsentUnknown"));
	else if (queued === 1) items.push(t("agents.remove.unsentOne"));
	else if (queued > 1) items.push(t("agents.remove.unsentMany", { n: queued }));
	if (draft) items.push(t("agents.remove.draft"));
	if (items.length) return t("agents.remove.unsent", { items: listOf(items) });
}
