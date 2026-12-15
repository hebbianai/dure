// Store wiring for one agent row: the facts about the agent itself, where it
// stands among the agents that manage it and what it manages. The list that
// shows the row supplies where it stands in that list (its state, why it is
// listed, since when, its Space, and the agent the list sits under), so pane
// locations are read once per list.
import { useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { agentIndexOf, useIndexedAgent } from "@/components/agents/useAgentIndex";
import {
	useAgentManagedSummary,
	useAgentRelations,
} from "@/components/agents/useAgentRelations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentRowFacts } from "@/lib/agents/agentRowModel";
import { agentTitle } from "@/lib/agents/agentTitle";
import { pendingApproval } from "@/lib/agents/approvalRequest";
import { hostWaitOf } from "@/lib/agents/inputReason";
import {
	conversationPresentationRevision,
	conversationPrompt,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { programStatusNotice } from "@/lib/agents/programStatus";
import { programStatusAppLabel } from "@/lib/agents/providerCatalog";
import { pendingQuestion } from "@/lib/agents/questionRequest";
import { shellRelationNodeIndexOf } from "@/lib/agents/relations/shellRelationNodes";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { shellPaneSession, shellPaneTitle } from "@/lib/spaces/shellRow";
import { agentRowPrompt } from "@/lib/spaces/unopenedAgentPresentation";
import { agentAccountName } from "@/lib/agents/agentLaunchCredential";
import { useStore } from "@/store";

/** What the list knows about the row's place in it. */
export type AgentRowPlacement = Pick<
	AgentRowFacts,
	| "state"
	| "needsPerson"
	| "hasResult"
	| "unread"
	| "sinceMs"
	| "branch"
	| "spaceName"
	| "projectNamedAbove"
> & {
	/** The agent the list sits under, as a manager's team line does: the
	 * row's path then names only the managers below it. */
	readonly below?: string;
};

/** The title every row shows for each relation node in `keys` — an Agent,
 * or a plain shell, named by its first pane as its Spaces row is — in the
 * same order; undefined for a key that names neither. */
export function useAgentRowTitles(
	keys: readonly string[],
): readonly (string | undefined)[] {
	return useStore(
		useShallow((state) => {
			const agents = agentIndexOf(state.agents);
			const shells = shellRelationNodeIndexOf(state).byKey;
			return keys.map((key) => {
				const agent = agents.get(key);
				if (agent) return agentTitle(agent, state);
				const pane = shells.get(key)?.panes[0];
				return pane ? shellPaneTitle(shellPaneSession(pane, state)) : undefined;
			});
		}),
	);
}

/** The name of the project `agentId`'s agent belongs to; undefined for no
 * agent, or one with no registered project. */
export function useAgentProjectName(
	agentId: string | undefined,
): string | undefined {
	const projectId = useIndexedAgent(agentId ?? "")?.projectId;
	return useStore(
		(state) =>
			projectId === undefined
				? undefined
				: state.projects.find((project) => project.id === projectId)?.name,
	);
}

/** The name of the account `agent` runs on; undefined for the provider's
 * own login. */
export function useAgentAccountName(
	agent: Parameters<typeof agentAccountName>[0] | undefined,
): string | undefined {
	return useStore((state) =>
		agent ? agentAccountName(agent, state.accounts) : undefined,
	);
}

export function useAgentRowFacts(
	agentId: string,
	{ below, ...placement }: AgentRowPlacement,
): AgentRowFacts | undefined {
	const agent = useIndexedAgent(agentId);
	const sessionId = agent?.sessionId ?? "";
	const runtime = useStore((state) => state.sessionAgentRuntimeState[sessionId]);
	const promptActivity = useStore((state) => state.sessionActivity[sessionId]);
	const continuesAtMs = useAgentAttention((state) => state.recoveryWaits[agentId]);
	const heldReason = useAgentAttention((state) => state.recoveryHeld[agentId]);
	const limitResetsAtMs = useAgentAttention(
		(state) => state.recoveryLimits[agentId],
	);
	const heldAccount = useAgentAccountName(agent);
	const switchingAccount = useAgentAttention(
		(state) => state.switchingAccount[agentId],
	);
	const projectName = useAgentProjectName(agentId);
	// Titles read provider-reported conversation titles too, so a new one
	// re-renders the row.
	const presentationRevision = useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const title = useStore((state) =>
		agent ? agentTitle(agent, state) : undefined,
	);
	const relations = useAgentRelations();
	const managerIds = useMemo(
		() => relations.chain(agentId, below),
		[relations, agentId, below],
	);
	const managerTitles = useAgentRowTitles(managerIds);
	const path = useMemo(
		() => managerTitles.filter((title) => title !== undefined),
		[managerTitles],
	);
	const managed = useAgentManagedSummary(agentId);
	const prompt = useMemo(
		() =>
			agent
				? agentRowPrompt(
						promptActivity,
						conversationPrompt(agent.id, managedConversationId(agent)),
					)
				: undefined,
		[agent, promptActivity, presentationRevision],
	);
	if (!agent || title === undefined) return undefined;
	const waiting = placement.needsPerson !== undefined;
	const running = runtime?.lifecycle === "running";
	// What the program reports, for a row the needs-person authority put
	// here. On a result its report is history.
	const notice =
		waiting && running ? programStatusNotice(runtime.programStatus) : undefined;
	const programNotice = notice && {
		kind: notice.kind,
		...(notice.app ? { app: programStatusAppLabel(notice.app) } : {}),
		...(notice.message ? { message: notice.message } : {}),
	};
	const hostWait = waiting ? hostWaitOf(runtime) : undefined;
	const approval =
		placement.needsPerson?.reason === "approval"
			? pendingApproval(runtime)?.request
			: undefined;
	const questions =
		placement.needsPerson?.reason === "input"
			? pendingQuestion(runtime)?.request.questions.map(
					(asked) => asked.question,
				)
			: undefined;
	return {
		...placement,
		agentId: agent.id,
		title,
		...(projectName ? { projectName } : {}),
		...(path.length > 0 ? { path } : {}),
		...(managed ? { managed } : {}),
		...(programNotice ? { programNotice } : {}),
		...(hostWait ? { hostWait } : {}),
		...(approval
			? {
					approval: {
						toolName: approval.toolName,
						...(approval.summary ? { summary: approval.summary } : {}),
					},
				}
			: {}),
		...(questions ? { questions } : {}),
		...(prompt ? { prompt } : {}),
		...(continuesAtMs === undefined ? {} : { continuesAtMs }),
		...(heldReason ? { heldReason } : {}),
		...(heldAccount ? { heldAccount } : {}),
		...(switchingAccount ? { switchingAccount } : {}),
		...(limitResetsAtMs === undefined ? {} : { limitResetsAtMs }),
	};
}
