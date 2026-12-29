import { isActiveProvider } from "@/lib/agents/providerCatalog";
import { askServerSignIn } from "@/components/agents/ServerSignInQuestion";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { useAgentAccountName } from "@/components/agents/useAgentRowFacts";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { useExitedAtSignIn } from "@/components/sessions/useExitedAtSignIn";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { serverSignInTarget } from "@/lib/agents/serverSignIn";
import {
	managedAgentAwaitsFirstStart,
	startAgentFirstSessionInPane,
} from "@/lib/sessions/launch/managedAgentFirstStart";
import { canResumeEndedAgent } from "@/lib/sessions/managed/endedAgentResumability";
import { managedAgentWorktreeRecovery } from "@/lib/sessions/managed/managedAgentWorktreeRecovery";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { resumeEndedAgent } from "@/lib/sessions/managed/resumeEndedAgent";
import {
	openConversationInWorkImporter,
	type SessionsPaneTarget,
} from "@/lib/sessions/sessionsPaneTarget";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { agentPaneContext } from "@/lib/workspace/pane/agentPaneContext";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export { resumeEndedAgent };

/** What a surface outside the Agent's pane does with it. */
export interface EndedSessionSurface {
	/** The Agent's pane, when it has one in this window. */
	readonly paneId?: string;
	/** Shows the Agent the conversation goes on in. */
	readonly showAgent: (agentId: string) => void;
	/** Signs the Agent's account in where the surface shows it. Absent when it
	 * has no place for that. */
	readonly signIn?: () => void;
	/** Opens the held conversation in the surface's past-session browser. */
	readonly openHeldConversation?: (
		target: Omit<SessionsPaneTarget, "nonce">,
	) => void;
	readonly close: () => void;
}

/** The way on from an ended Agent in a Work column or a large window: the
 * Agent its conversation goes on in, or the same exact Resume its pane has,
 * with or without a pane. */
export function useEndedSessionRecovery(
	agent: Agent,
	{
		paneId,
		showAgent,
		signIn,
		openHeldConversation,
		close,
	}: EndedSessionSurface,
): { readonly recovery: TerminalAttachRecovery; readonly signInRequired: boolean } {
	const signInRequired = useExitedAtSignIn(agent) && isActiveProvider(agent.provider);
	const accountName = useAgentAccountName(agent);
	const continuation = useConversationContinuation(agent);
	const projects = useStore((state) => state.projects);
	const project = projects.find(({ id }) => id === agent.projectId);
	const hosts = useStore((state) => state.sshHosts);
	const accounts = useStore((state) => state.accounts);
	const serverSignIn = serverSignInTarget(agent, project, hosts, accounts);
	const conversationId = managedConversationId(agent) ?? "";
	const resumable = canResumeEndedAgent(agent, projects) || (signInRequired && !conversationId && project !== undefined);
	const panelId = paneId ?? `agent:${agent.id}`;
	const awaitsFirstStart = isActiveProvider(agent.provider) && managedAgentAwaitsFirstStart(agent);
	const restingSinceMs = useAgentAttention((state) => state.restingSince[agent.id]);
	const restart = useFinishAgentRestart(agent, paneId);
	const recovery: TerminalAttachRecovery = {
		ownerKey: JSON.stringify([agent.id, agent.sessionId, conversationId]),
		intent: "resume",
		transitioning: !!restart,
		restart,
		...(resumable ? {} : { unresumable: true }),
		remote: agent.runtimeBinding?.source === "ssh",
		worktree: managedAgentWorktreeRecovery(agent, project),
		...(signIn
			? { signIn: { ...(accountName ? { accountName } : {}), signIn } }
			: {}),
		...(serverSignIn
			? { askServerSignIn: askServerSignIn(serverSignIn) }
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
						const target = {
							provider: agent.provider,
							conversationId,
							sessionId: holder.sessionId,
							workspaceId: holder.workspaceId,
						};
						if (openHeldConversation) openHeldConversation(target);
						else void openConversationInWorkImporter(target);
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
		resume: () => resumeEndedAgent(agent, panelId),
		...(restingSinceMs === undefined ? {} : { restingSinceMs }),
		...(awaitsFirstStart
			? { startSession: () => startAgentFirstSessionInPane(agent.id, panelId) }
			: {}),
	};
	return { recovery, signInRequired };
}
