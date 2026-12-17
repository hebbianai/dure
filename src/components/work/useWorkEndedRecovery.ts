import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { useExitedAtSignIn } from "@/components/sessions/useExitedAtSignIn";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { recoverManagedConversationPane } from "@/lib/sessions/managed/managedConversationRecovery";
import { managedAgentWorktreeRecovery } from "@/lib/sessions/managed/managedAgentWorktreeRecovery";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { agentPaneContext } from "@/lib/workspace/pane/agentPaneContext";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The way on from an ended Agent in a Work column: the Agent its
 * conversation goes on in, or the same exact Resume its pane has, with or
 * without a pane. The column shows the composer by itself once it runs. */
export function useWorkEndedRecovery(
	agent: Agent,
	paneId: string | undefined,
): { readonly recovery: TerminalAttachRecovery; readonly signInRequired: boolean } {
	const signInRequired = useExitedAtSignIn(agent);
	const accountId = agentCredentialReferenceId(agent);
	const accountName = useStore(
		(state) => state.accounts.find(({ id }) => id === accountId)?.name,
	);
	const continuation = useConversationContinuation(agent);
	const select = useWorkViewStore((state) => state.select);
	const closeColumn = useWorkViewStore((state) => state.closeColumn);
	const project = useStore((state) =>
		state.projects.find(({ id }) => id === agent.projectId),
	);
	const conversationId = managedConversationId(agent) ?? "";
	const panelId = paneId ?? `agent:${agent.id}`;
	const recovery: TerminalAttachRecovery = {
		ownerKey: JSON.stringify([agent.id, agent.sessionId, conversationId]),
		intent: "resume",
		worktree: managedAgentWorktreeRecovery(agent, project),
		// Signing in runs in a terminal of the agent's pane, which says the same
		// and has the account choice beside it.
		signIn: {
			...(accountName ? { accountName } : {}),
			signIn: () => void revealAgent(agent.id),
		},
		context: agentPaneContext({
			agentId: agent.id,
			paneId: panelId,
			sessionId: agent.sessionId,
			conversationId,
		}),
		checkingContinuation: continuation.state === "checking",
		heldElsewhere: continuation.state === "held",
		...("agentId" in continuation
			? {
					continuation: {
						agentName: continuation.name,
						show: () => select(continuation.agentId),
					},
				}
			: {}),
		close: () => closeColumn(agent.id),
		resume: () =>
			recoverManagedConversationPane(agent.id, panelId, conversationId),
	};
	return { recovery, signInRequired };
}
