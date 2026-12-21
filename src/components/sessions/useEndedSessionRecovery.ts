import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { useExitedAtSignIn } from "@/components/sessions/useExitedAtSignIn";
import { agentAccountName } from "@/lib/agents/agentLaunchCredential";
import {
	managedAgentAwaitsFirstStart,
	startManagedAgentFirstSession,
} from "@/lib/sessions/launch/managedAgentFirstStart";
import { managedAgentWorktreeRecovery } from "@/lib/sessions/managed/managedAgentWorktreeRecovery";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { recoverManagedConversationPane } from "@/lib/sessions/managed/managedConversationRecovery";
import { openConversationInSessions } from "@/lib/sessions/sessionsPaneTarget";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { agentPaneContext } from "@/lib/workspace/pane/agentPaneContext";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What a surface outside the Agent's pane does with it. */
export interface EndedSessionSurface {
	/** The Agent's pane, when it has one in this window. */
	readonly paneId?: string;
	/** Shows the Agent the conversation goes on in. */
	readonly showAgent: (agentId: string) => void;
	/** Signing in runs in a terminal of the Agent's pane, which says the same
	 * and has the account choice beside it. Absent when there is none. */
	readonly signIn?: () => void;
	readonly close: () => void;
}

/** The way on from an ended Agent in a Work column or a large window: the
 * Agent its conversation goes on in, or the same exact Resume its pane has,
 * with or without a pane. */
export function useEndedSessionRecovery(
	agent: Agent,
	{ paneId, showAgent, signIn, close }: EndedSessionSurface,
): { readonly recovery: TerminalAttachRecovery; readonly signInRequired: boolean } {
	const signInRequired = useExitedAtSignIn(agent);
	const accountName = useStore((state) =>
		agentAccountName(agent, state.accounts),
	);
	const continuation = useConversationContinuation(agent);
	const project = useStore((state) =>
		state.projects.find(({ id }) => id === agent.projectId),
	);
	const conversationId = managedConversationId(agent) ?? "";
	const panelId = paneId ?? `agent:${agent.id}`;
	const awaitsFirstStart = managedAgentAwaitsFirstStart(agent);
	const recovery: TerminalAttachRecovery = {
		ownerKey: JSON.stringify([agent.id, agent.sessionId, conversationId]),
		intent: "resume",
		worktree: managedAgentWorktreeRecovery(agent, project),
		...(signIn
			? { signIn: { ...(accountName ? { accountName } : {}), signIn } }
			: {}),
		context: agentPaneContext({
			agentId: agent.id,
			paneId: panelId,
			sessionId: agent.sessionId,
			conversationId,
		}),
		checkingContinuation: continuation.state === "checking",
		heldElsewhere: continuation.state === "held",
		...(continuation.checkRevision !== undefined
			? { continuationCheckRevision: continuation.checkRevision }
			: {}),
		...(continuation.state === "held" && continuation.holder && conversationId
			? {
					openHeldSession: () => {
						const holder = continuation.holder;
						if (!holder) return;
						void openConversationInSessions({
							provider: agent.provider,
							conversationId,
							sessionId: holder.sessionId,
							workspaceId: holder.workspaceId,
						});
					},
				}
			: {}),
		...("agentId" in continuation
			? {
					continuation: {
						agentName: continuation.name,
						show: () => showAgent(continuation.agentId),
					},
				}
			: {}),
		close,
		resume: () =>
			awaitsFirstStart
				? startManagedAgentFirstSession(agent.id)
				: recoverManagedConversationPane(agent.id, panelId, conversationId),
		...(awaitsFirstStart
			? { startSession: () => startManagedAgentFirstSession(agent.id) }
			: {}),
	};
	return { recovery, signInRequired };
}
