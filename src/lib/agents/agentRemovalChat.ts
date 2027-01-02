import { countQueuedMessages } from "../../../cli/lib/contracts/agent-removal.mjs";
import type { AgentRemovalPlan } from "@/lib/agents/agentRemovalRuntime";
import { isTauri } from "@/lib/ipc/core";
import { agentDraftWindow, hasLocalAgentDraft } from "@/lib/workspace/window/mountedPaneWindow";
import { listOf, t } from "@/lib/i18n";
import { createDureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import type { Agent } from "@/types";

export interface AgentRemovalChat {
	readonly queued: number | null;
	readonly draft: boolean;
	readonly draftWindow?: string;
	readonly keepWorktree: boolean;
}

function keepChatWorktree(runtime: DureAgentRuntimeInspectResultV1): boolean {
	// The holder is only named after a refusal. Recovery can still be
	// waiting for the first one after a restart.
	return runtime.state === "transitioning" && (
		!!runtime.conversationHolderSessionId ||
		(runtime.stage === "source_stopped" && runtime.targetInteractionProfile === "structured_protocol")
	);
}

/** Worktree removal stops other Agents first. Check the remaining Chats on
 * their original routes before we could stop a holder or delete its files. */
export async function worktreeHasConversationHolder(plans: readonly AgentRemovalPlan[]) {
	for (const { agent, stopAuthority } of plans) {
		if (!agent.interactionProfile || stopAuthority.kind !== "backend") continue;
		const { client, routeAuthority } = stopAuthority.target;
		if (keepChatWorktree(await client.inspectExact(agent.id, routeAuthority))) return true;
	}
	return false;
}

/** Read without opening a Chat or waking its session. The backend owns the
 * queue, while this device can also have a draft for the Agent. */
export async function readAgentRemovalChat(agent: Agent): Promise<AgentRemovalChat | undefined> {
	const local = hasLocalAgentDraft(agent.id);
	const owner = !local && isTauri() ? await agentDraftWindow(agent.id).catch(() => null) : undefined;
	const draft = local || !!owner;
	const draftWindow = owner ?? undefined;
	if (!agent.interactionProfile) {
		// A terminal Agent can still have a draft in its Work composer.
		if (!draft && owner !== null) return undefined;
		return { queued: owner === null ? null : 0, draft, draftWindow, keepWorktree: false };
	}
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
	return {
		queued: owner === null && queued === 0 ? null : queued,
		draft,
		draftWindow,
		keepWorktree: !runtime || keepChatWorktree(runtime),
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
