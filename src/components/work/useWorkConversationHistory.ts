import type { AgentConversationList } from "@/components/agents/AgentConversationControls";
import {
	agentConversationHistory,
	useAgentConversationHistoryActionLease,
} from "@/components/agents/AgentConversationHistoryControl";
import { useAgentConversations } from "@/components/agents/useAgentConversations";
import { useAgentDisplayState } from "@/components/agents/useAgentDisplayState";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { resumeFailureText } from "@/components/work/useWorkResume";
import { evaluateAgentProviderMutation } from "@/lib/agents/agentProviderMutationPolicy";
import { t } from "@/lib/i18n";
import {
	launchManagedConversationTargetInSibling,
	recoverExitedManagedConversationPane,
} from "@/lib/sessions/managed/managedConversationLaunch";
import { showErrorToast } from "@/lib/toast";
import { workRowKeyOf } from "@/lib/work/agentInWork";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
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
	row: WorkRow,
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
			useWorkConversationStore.getState().replace(row.key, workRowKeyOf(launched));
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
			// The column goes on with what the two wrote to each other, so the
			// conversation shows beside it.
			if (row.direct) useWorkSideStore.getState().openTab(row.key, "work");
		},
		projectKind: project?.kind,
		resuming: false,
	});
	return history && { list: history.list, load: () => void load() };
}

const errorText = (error: unknown) =>
	error instanceof Error ? error.message : String(error);
