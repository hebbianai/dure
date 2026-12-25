// Store wiring for one agent row: the facts about the agent itself, where it
// stands among the agents that manage it and what it manages. The list that
// shows the row supplies where it stands in that list (its state, why it is
// listed, since when, its Space, and the agent the list sits under), so pane
// locations are read once per list.
import { useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import {
	agentIndexOf,
	useIndexedAgent,
} from "@/components/agents/useAgentIndex";
import {
	useAgentManagedSummary,
	useAgentRelations,
} from "@/components/agents/useAgentRelations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentAccountName } from "@/lib/agents/agentLaunchCredential";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import type {
	AgentRecoveryNote,
	AgentRowFacts,
} from "@/lib/agents/agentRowModel";
import { agentTitle } from "@/lib/agents/agentTitle";
import { pendingApproval } from "@/lib/agents/approvalRequest";
import {
	conversationPresentationRevision,
	conversationPrompt,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { hostWaitOf } from "@/lib/agents/inputReason";
import { programStatusNotice } from "@/lib/agents/programStatus";
import { programStatusAppLabel } from "@/lib/agents/providerCatalog";
import { pendingQuestion } from "@/lib/agents/questionRequest";
import { shellRelationNodeIndexOf } from "@/lib/agents/relations/shellRelationNodes";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { saidUnreachable } from "@/lib/platform/backendStatus";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { shellPaneSession, shellPaneTitle } from "@/lib/spaces/shellRow";
import { agentRowPrompt } from "@/lib/spaces/unopenedAgentPresentation";
import { useStore } from "@/store";
import type { Agent } from "@/types";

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
	return useAgentRowPresentation(keys).titles;
}

// Titles and prompts can change outside the app store. Follow the provider
// once per reader, including paths and fold labels rendered on their own.
function useAgentRowPresentation(keys: readonly string[]) {
	const presentationRevision = useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const titles = useStore(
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
	return { titles, presentationRevision };
}

/** The name of the project `agentId`'s agent belongs to; undefined for no
 * agent, or one with no registered project. */
function useAgentProjectName(
	agentId: string | undefined,
): string | undefined {
	const projectId = useIndexedAgent(agentId ?? "")?.projectId;
	return useStore((state) =>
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

/** The server `agent` runs on, by its SSH Host's name, as in Spaces, or by its
 * backend profile's. */
function serverName(
	state: ReturnType<typeof useStore.getState>,
	agent: Agent,
): string {
	const project = projectIndexFor(state.projects).byId.get(agent.projectId);
	const profileId = agentManagerBackendProfileId(agent);
	return (
		state.sshHosts.find((host) => host.id === project?.sshHostId)?.name ??
		(profileId === "local" ? undefined : profileId) ??
		t("common.remote")
	);
}

/** The name of the server `agentId` runs on, for a list of that server's
 * agents. */
export function useAgentServerName(agentId: string): string | undefined {
	return useStore((state) => {
		const agent = agentIndexOf(state.agents).get(agentId);
		return agent && serverName(state, agent);
	});
}

/** Where `agentId` runs, in words: "on build-box", and that its backend can't
 * be reached while its status says so. An agent listed under another says it
 * when it runs on a remote backend other than that one's (#1799), and one
 * listed by itself when its repository has copies on several computers and it
 * is not on this one (#2823). */
function useRunsElsewhere(
	agentId: string,
	below: string | undefined,
): string | undefined {
	const elsewhere = useStore(
		useShallow((state) => {
			const index = agentIndexOf(state.agents);
			const agent = index.get(agentId);
			if (!agent) return undefined;
			const projects = projectIndexFor(state.projects);
			const hostId = projects.byId.get(agent.projectId)?.sshHostId;
			const backend = agentManagerBackendProfileId(agent);
			const profileId = backend === "local" ? undefined : backend;
			if (below === undefined) {
				if (
					!(hostId || profileId) ||
					!projects.onSeveralComputers(agent.projectId)
				) {
					return undefined;
				}
			} else {
				const manager = index.get(below);
				// A manager no backend runs runs on this computer, as its
				// sessions do.
				const managerRunsOn =
					(manager && agentManagerBackendProfileId(manager)) ?? "local";
				if (!manager || !profileId || profileId === managerRunsOn) {
					return undefined;
				}
			}
			return {
				profileId,
				location: serverName(state, agent),
			};
		}),
	);
	const unreachable = useBackendCompatibilityStore(saidUnreachable(elsewhere?.profileId));
	if (elsewhere === undefined) return undefined;
	return unreachable
		? t("agents.row.runsOnUnreachable", { location: elsewhere.location })
		: t("agents.row.runsOn", { location: elsewhere.location });
}

/** What an agent's backend recovery last reported for it, as
 * `agentRecoveryNote` reads it. The held account's name is the reader's to
 * add. */
export function useAgentRecovery(
	agentId: string,
): Omit<AgentRecoveryNote, "heldAccount"> {
	const continuesAtMs = useAgentAttention(
		(state) => state.recoveryWaits[agentId],
	);
	const heldReason = useAgentAttention((state) => state.recoveryHeld[agentId]);
	const limitResetsAtMs = useAgentAttention(
		(state) => state.recoveryLimits[agentId],
	);
	const switchingAccount = useAgentAttention(
		(state) => state.switchingAccount[agentId],
	);
	return { continuesAtMs, heldReason, limitResetsAtMs, switchingAccount };
}

export function useAgentRowFacts(
	agentId: string,
	{ below, ...placement }: AgentRowPlacement,
): AgentRowFacts | undefined {
	const agent = useIndexedAgent(agentId);
	const sessionId = agent?.sessionId ?? "";
	const runtime = useStore(
		(state) => state.sessionAgentRuntimeState[sessionId],
	);
	const promptActivity = useStore((state) => state.sessionActivity[sessionId]);
	const { continuesAtMs, heldReason, limitResetsAtMs, switchingAccount } =
		useAgentRecovery(agentId);
	const heldAccount = useAgentAccountName(agent);
	const projectName = useAgentProjectName(agentId);
	const title = useStore((state) =>
		agent ? agentTitle(agent, state) : undefined,
	);
	const relations = useAgentRelations();
	const managerIds = useMemo(
		() => relations.chain(agentId, below),
		[relations, agentId, below],
	);
	const { titles: managerTitles, presentationRevision } =
		useAgentRowPresentation(managerIds);
	const path = useMemo(
		() => managerTitles.filter((title) => title !== undefined),
		[managerTitles],
	);
	const managed = useAgentManagedSummary(agentId);
	const location = useRunsElsewhere(agentId, below);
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
		...(location ? { location } : {}),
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
