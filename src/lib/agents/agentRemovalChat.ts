import { countQueuedMessages } from "../../../cli/lib/contracts/agent-removal.mjs";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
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
	readonly interactionSessionId?: string;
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
		if (stopAuthority.kind !== "backend") continue;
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
	// Another client can switch a Terminal to Chat before the desktop
	// updates its row. Prefer the current backend binding for the queue.
	const profileId = agent.canonicalSpawn?.backendProfileId ?? agentManagerBackendProfileId(agent);
	const runtime = profileId ? await createDureAgentRuntimeClient({ profileId })
		.inspect(agent.id)
		.catch(() => null) : null;
	const interactionSessionId = runtime?.state === "stable" && runtime.interactionProfile === "structured_protocol"
		? runtime.interactionSessionId : agent.interactionProfile?.interactionSessionId;
	const enteringChat = runtime && "targetInteractionProfile" in runtime && runtime.targetInteractionProfile === "structured_protocol";
	if (!interactionSessionId && !enteringChat) {
		// A terminal Agent can still have a draft in its Work composer.
		if (!draft && owner !== null) return undefined;
		return { queued: owner === null ? null : 0, draft, draftWindow, keepWorktree: false };
	}
	if (!interactionSessionId || !profileId || !runtime) {
		return { queued: null, draft, draftWindow, interactionSessionId, keepWorktree: true };
	}
	const conversation = createDureAgentConversationClient({ profileId });
	const queued = await countQueuedMessages(
		(afterSequence) => conversation.readQueue(
			{ schemaVersion: 1, interactionSessionId, afterSequence }, runtime.routeAuthority,
		),
		interactionSessionId,
	);
	return {
		interactionSessionId,
		queued: owner === null && queued === 0 ? null : queued,
		draft,
		draftWindow,
		keepWorktree: keepChatWorktree(runtime),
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
