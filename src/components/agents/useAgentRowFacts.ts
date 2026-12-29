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
import { agentUsesBackendLogins } from "@/lib/agents/agentAccountChoices";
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
import { PROVIDERS, programStatusAppLabel } from "@/lib/agents/providerCatalog";
import { pendingQuestion } from "@/lib/agents/questionRequest";
import { shellRelationNodeIndexOf } from "@/lib/agents/relations/shellRelationNodes";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { type BackendStatus, saidGone, saidUnreachable } from "@/lib/platform/backendStatus";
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

/** The name of the account `agent` runs on, among this computer's accounts
 * where its logins are this computer's; undefined for the provider's own
 * login. */
export function useAgentAccountName(
	agent: Agent | undefined,
): string | undefined {
	return useStore((state) =>
		agent
			? agentAccountName(
					agent,
					state.accounts,
					agentUsesBackendLogins(
						agent,
						projectIndexFor(state.projects).byId.get(agent.projectId),
					),
				)
			: undefined,
	);
}

/** The server `agent` runs on, by its SSH Host's name, as in Spaces, or by its
 * backend profile's. */
export function agentServerName(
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
		return agent && agentServerName(state, agent);
	});
}

/** The same for each of `agentIds`, in their order. */
export function useAgentServerNames(
	agentIds: readonly string[],
): readonly (string | undefined)[] {
	return useStore(
		useShallow((state) => {
			const index = agentIndexOf(state.agents);
			return agentIds.map((id) => {
				const agent = index.get(id);
				return agent && agentServerName(state, agent);
			});
		}),
	);
}

/** The server `agent` runs on, when one does: its name, and the backend whose
 * reach the words about it follow. */
function serverOf(
	state: ReturnType<typeof useStore.getState>,
	agent: Agent,
):
	| { readonly profileId: string | undefined; readonly location: string }
	| undefined {
	const hostId = projectIndexFor(state.projects).byId.get(
		agent.projectId,
	)?.sshHostId;
	const backend = agentManagerBackendProfileId(agent);
	const profileId = backend === "local" ? undefined : backend;
	return hostId || profileId
		? { profileId, location: agentServerName(state, agent) }
		: undefined;
}

/** The name of the server `agentId` runs on; undefined on this computer. */
export function useAgentServerElsewhere(agentId: string): string | undefined {
	return useStore((state) => {
		const agent = agentIndexOf(state.agents).get(agentId);
		return agent && serverOf(state, agent)?.location;
	});
}

/** What stops the way to the backend of profile `profileId`, as its status says. */
const outOfReach =
	(profileId: string | undefined) =>
	(state: {
		readonly backends: readonly BackendStatus[];
	}): "gone" | "unreachable" | undefined =>
		saidGone(profileId)(state)
			? "gone"
			: saidUnreachable(profileId)(state)
				? "unreachable"
				: undefined;

/** "on build-box", and that its backend can't be reached or is gone from its
 * server (#2245) while its status says so. */
function runsOnWords(
	location: string,
	stopped: ReturnType<ReturnType<typeof outOfReach>>,
): string {
	switch (stopped) {
		case "gone":
			return t("agents.row.runsOnGone", { location });
		case "unreachable":
			return t("agents.row.runsOnUnreachable", { location });
		default:
			return t("agents.row.runsOn", { location });
	}
}

/** Where `agentId` runs, in words, for its row. An agent listed under another
 * says it when it runs on a remote backend other than that one's (#1799), and
 * one listed by itself when its repository has copies on several computers and
 * it is not on this one (#2823). */
function useRunsElsewhere(
	agentId: string,
	below: string | undefined,
): string | undefined {
	const elsewhere = useStore(
		useShallow((state) => {
			const index = agentIndexOf(state.agents);
			const agent = index.get(agentId);
			const server = agent && serverOf(state, agent);
			if (!agent || !server) return undefined;
			if (below === undefined) {
				return projectIndexFor(state.projects).onSeveralComputers(
					agent.projectId,
				)
					? server
					: undefined;
			}
			const manager = index.get(below);
			// A manager no backend runs runs on this computer, as its
			// sessions do.
			const managerRunsOn =
				(manager && agentManagerBackendProfileId(manager)) ?? "local";
			return manager && server.profileId && server.profileId !== managerRunsOn
				? server
				: undefined;
		}),
	);
	const stopped = useBackendCompatibilityStore(outOfReach(elsewhere?.profileId));
	return elsewhere && runsOnWords(elsewhere.location, stopped);
}

/** The same words for each of `agentIds` that a server runs, in their order,
 * and nothing for one on this computer. For a list whose lines are not agent
 * rows under their manager, so a line that says nothing always means this
 * computer: a Work conversation's Team tab lists jobs (#3557). */
export function useAgentsOnServers(
	agentIds: readonly string[],
): readonly (string | undefined)[] {
	const serversOf = (state: ReturnType<typeof useStore.getState>) => {
		const index = agentIndexOf(state.agents);
		return agentIds.map((id) => {
			const agent = index.get(id);
			return agent && serverOf(state, agent);
		});
	};
	// A flat list from each store, which compares a selection item by item.
	const locations = useStore(
		useShallow((state) => serversOf(state).map((server) => server?.location)),
	);
	const profileIds = useStore(
		useShallow((state) => serversOf(state).map((server) => server?.profileId)),
	);
	const stopped = useBackendCompatibilityStore(
		useShallow((state) => profileIds.map((id) => outOfReach(id)(state))),
	);
	return useMemo(
		() =>
			locations.map((location, index) =>
				location === undefined
					? undefined
					: runsOnWords(location, stopped[index]),
			),
		[locations, stopped],
	);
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
	const fault = useAgentAttention((state) => state.recoveryFaults[agentId]);
	const heldReason = useAgentAttention((state) => state.recoveryHeld[agentId]);
	const limitResetsAtMs = useAgentAttention(
		(state) => state.recoveryLimits[agentId]?.resetsAtMs,
	);
	const switchingAccount = useAgentAttention(
		(state) => state.switchingAccount[agentId],
	);
	const restingSinceMs = useAgentAttention(
		(state) => state.restingSince[agentId],
	);
	return { continuesAtMs, fault, heldReason, limitResetsAtMs, switchingAccount, restingSinceMs };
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
	const { continuesAtMs, fault, heldReason, limitResetsAtMs, switchingAccount, restingSinceMs } =
		useAgentRecovery(agentId);
	const restsAfterFailure = useAgentAttention((state) => state.restingAfterFailure[agentId]);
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
		providerName: PROVIDERS[agent.provider].label,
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
		...(fault ? { fault } : {}),
		...(heldReason ? { heldReason } : {}),
		...(heldAccount ? { heldAccount } : {}),
		...(switchingAccount ? { switchingAccount } : {}),
		...(limitResetsAtMs === undefined ? {} : { limitResetsAtMs }),
		...(restingSinceMs === undefined ? {} : { restingSinceMs }),
		...(restsAfterFailure ? { restsAfterFailure } : {}),
	};
}
