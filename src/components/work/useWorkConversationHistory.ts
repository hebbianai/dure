import type { AgentConversationList } from "@/components/agents/AgentConversationControls";
import {
	agentConversationHistory,
	useAgentConversationHistoryActionLease,
} from "@/components/agents/AgentConversationHistoryControl";
import { useAgentConversations } from "@/components/agents/useAgentConversations";
import { useAgentDisplayState } from "@/components/agents/useAgentDisplayState";
import { resumeFailureText } from "@/components/work/useWorkResume";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { evaluateAgentProviderMutation } from "@/lib/agents/agentProviderMutationPolicy";
import { t } from "@/lib/i18n";
import {
	launchManagedConversationTargetInSibling,
	recoverExitedManagedConversationPane,
} from "@/lib/sessions/managed/managedConversationLaunch";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { showErrorToast } from "@/lib/toast";
import { workRowKeyOf } from "@/lib/work/agentInWork";
import { directOfAgent } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { workRowBox } from "@/lib/work/workRowBox";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** An agent's conversation history in its Work column (#4172), by the rules
 * of its pane's (`agentConversationHistory`), with or without that pane. The
 * chosen conversation shows in the same column: the agent that has it already,
 * or a new one beside this one, which goes on. An ended agent goes on with it
 * itself, in the column it has. */
export function useWorkConversationHistory(
	agent: Agent,
	rowKey: string,
): { list: AgentConversationList; load(): void } | null {
	const actionLease = useAgentConversationHistoryActionLease();
	const accounts = useStore((state) => state.accounts);
	const sshHosts = useStore((state) => state.sshHosts);
	const project = useStore((state) =>
		state.projects.find(({ id }) => id === agent.projectId),
	);
	const { state, observed } = useAgentDisplayState(agent);
	const binding = agent.runtimeBinding;
	// A Chat has no session to take over: it stays, and another starts beside.
	const ended = observed && state === "exited" && !agent.interactionProfile;
	const { conversations, load } = useAgentConversations({
		agent,
		accounts,
		project,
		sshHosts,
		onFailure: (error) => {
			if (error !== undefined) showErrorToast(errorText(error));
		},
	});
	const show = (shown: Agent) => {
		useWorkConversationStore.getState().replace(rowKey, workRowKeyOf(shown));
		showConversation(shown);
	};
	const history = agentConversationHistory({
		actionLease,
		activeConversationId: agent.conversationId ?? null,
		activity: ended ? "exited" : "waiting",
		agent,
		binding,
		conversations,
		launchBeside: async (target) => {
			const launched = await launchManagedConversationTargetInSibling({
				sourceAgentId: agent.id,
				desktopId: null,
				existingOwner: "return",
				target,
			});
			show(launched);
		},
		mutationAllowed: evaluateAgentProviderMutation(binding, "conversation").allowed,
		mutationDisabledTitle: t("common.standaloneProviderSwapBlocked"),
		onError: (error) =>
			showErrorToast(ended ? resumeFailureText(error, true) : errorText(error)),
		onSwitchExisting: async (target) => {
			// Its pane's usual ID stands for it where it has none.
			const ended = { agentId: agent.id, panelId: `agent:${agent.id}` };
			await recoverExitedManagedConversationPane(
				target.kind === "fresh" ? { ...ended, target } : { ...ended, target },
			);
			showConversation(agent);
		},
		projectKind: project?.kind,
		resuming: false,
		showHolder: (agentId) => {
			const holder = useStore.getState().agents.find(({ id }) => id === agentId);
			if (holder) show(holder);
		},
	});
	return history && { list: history.list, load: () => void load() };
}

/** Shows the conversation beside the column where that shows something else:
 * what the person and the agent wrote to each other, or their first message. */
function showConversation(agent: Agent) {
	const direct = directOfAgent(directConversations().getState().rows, agentBackendProfileId(agent), agent.id);
	if (workRowBox({ written: !!direct, app: agent }, undefined) !== "agentWork")
		useWorkSideStore.getState().openTab(workRowKeyOf(agent), "work");
}

const errorText = (error: unknown) =>
	error instanceof Error ? error.message : String(error);
