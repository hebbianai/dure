import { useCallback, useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { useClockValue } from "@/components/spaces/useNowTick";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { unfinishedAgents, useAgentUnfinished } from "@/lib/agents/agentUnfinishedStore";
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { agentRemovalRegistrationIdentity, sameAgentRemovalTarget } from "@/lib/agents/agentRemovalRegistration";
import { agentTitle } from "@/lib/agents/agentTitle";
import { workRowName } from "@/lib/work/conversationList";
import { collectActiveLeadKeys, finishedClock, isFinishedWorkRow } from "@/lib/work/finishedAgents";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { readWorkConversationList } from "@/lib/work/workRows";
import { useTeamGithubVersion } from "@/lib/work/workTeamGithub";
import { confirmedTurns, forgetTurn, watchWorkTurns, workTurnReads, workTurnVerdicts } from "@/lib/work/workTurnReads";
import {
	projectWorkListView,
	type WorkListViewOptions,
	type WorkProjectedView,
	workRowConnection,
} from "@/lib/work/workListViewOptions";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";
import type {
	WorkGroup,
	WorkListChoices,
	WorkRowProject,
} from "@/lib/work/workSections";
import { useStore } from "@/store";

interface WorkListProjectionInput {
	readonly rows: readonly WorkRow[];
	readonly every: readonly WorkRow[];
	readonly groups: readonly WorkGroup<WorkRow>[];
	readonly choices: WorkListChoices;
	readonly projectOf?: (row: WorkRow) => WorkRowProject | undefined;
}

/** Projects the Work conversation list through the user's persisted sidebar
 * view options (organize, sort, filter, visible sections, custom sections),
 * keeping store reads out of `WorkConversationList`. */
export function useWorkListProjection(list: WorkListProjectionInput): {
	readonly view: WorkListViewOptions;
	readonly projected: WorkProjectedView<WorkRow>;
	readonly projectOf: (row: WorkRow) => WorkRowProject | undefined;
	readonly nameOf: (row: WorkRow) => string;
	readonly stillFinished: (row: WorkRow) => Promise<boolean>;
} {
	const organizeBy = useWorkListViewStore((state) => state.organizeBy);
	const sortBy = useWorkListViewStore((state) => state.sortBy);
	const filterBy = useWorkListViewStore((state) => state.filterBy);
	const showSections = useWorkListViewStore((state) => state.showSections);
	const showPreviews = useWorkListViewStore((state) => state.showPreviews);
	const bandFolded = useWorkListViewStore((state) => state.bandFolded);
	const customSections = useWorkListViewStore((state) => state.customSections);
	const listedStates = useAgentAttention(listedDisplayStates);
	const waitsForLead = useAgentAttention((state) => state.waitsForLead);
	// While its lead may still answer, a row stays among those at work.
	const displayStates = useMemo<typeof listedStates>(
		() => ({
			...listedStates,
			...Object.fromEntries(Object.keys(waitsForLead).map((agentId) => [agentId, "working"])),
		}),
		[listedStates, waitsForLead],
	);
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);

	const view = useMemo<WorkListViewOptions>(
		() => ({
			organizeBy,
			sortBy,
			filterBy,
			showSections,
			showPreviews,
			bandFolded,
			customSections,
		}),
		[
			organizeBy,
			sortBy,
			filterBy,
			showSections,
			showPreviews,
			bandFolded,
			customSections,
		],
	);

	const connectionOf = useCallback(
		(row: WorkRow) => workRowConnection(row, projects, sshHosts),
		[projects, sshHosts],
	);

	const nameOf = useCallback((row: WorkRow) => {
		const app = row.agent?.app;
		const title = app ? agentTitle(app, useStore.getState()) : undefined;
		return workRowName(row, title);
	}, []);

	const projectOf = useMemo(() => {
		if (list.projectOf) return list.projectOf;
		const byRow = new Map<string, WorkRowProject>();
		for (const group of list.groups) {
			if (
				group.section ||
				group.pinned ||
				!group.key.startsWith("project:") ||
				!group.name
			) {
				continue;
			}
			const project: WorkRowProject = {
				id: group.key.slice("project:".length),
				name: group.name,
				...(group.hint ? { hint: group.hint } : {}),
			};
			for (const row of group.rows) byRow.set(row.key, project);
		}
		return (row: WorkRow) => byRow.get(row.key);
	}, [list.projectOf, list.groups]);

	const { rows, every, choices } = list;
	const nowMs = useClockValue(useMemo(() => finishedClock(every), [every]));
	const runtime = useStore(useShallow(({ sessionAgentRuntimeState, structuredAgentRuntimeTiers }) =>
		({ sessionAgentRuntimeState, structuredAgentRuntimeTiers })));
	const attention = useAgentAttention(useShallow(({ turns, readMarks, watchedFinishes, restingSince, waitsForLead }) =>
		({ turns, readMarks, watchedFinishes, restingSince, waitsForLead })));
	const reads = useMemo(
		() => workTurnReads(every, choices, displayStates, nowMs, runtime, attention),
		[every, choices, displayStates, nowMs, runtime, attention],
	);
	const completed = useSyncExternalStore(
		useCallback((notify) => watchWorkTurns(reads, notify), [reads]),
		workTurnVerdicts,
	);
	useTeamGithubVersion();
	const unfinished = useAgentUnfinished(useShallow(unfinishedAgents));
	const finish = useMemo(
		() => ({ nowMs, turns: confirmedTurns(reads, completed), unfinished }),
		[nowMs, reads, completed, unfinished],
	);
	const projected = useMemo(
		() =>
			projectWorkListView({
				list: { rows, every },
				choices,
				view,
				projectOf,
				connectionOf,
				nameOf,
				displayStates,
				finish,
			}),
		[rows, every, choices, view, projectOf, connectionOf, nameOf, displayStates, finish],
	);

	// Cleanup can span many awaits. Read the stores directly, even if React
	// hasn't committed a render yet, using only the turns confirmed up front.
	const listedFinished = (target: WorkRow) => {
		const current = readWorkConversationList().every;
		const row = current.find((item) => item.key === target.key);
		if (!row || row.direct?.conversation !== target.direct?.conversation ||
			row.direct?.newest.seq !== target.direct?.newest.seq || row.atMs !== target.atMs) return;
		const app = useStore.getState();
		if (target.agent) {
			// Only an ended session is cleaned up; one that woke again is not.
			if (target.agent.session === "ended" && row.agent?.session !== "ended") return;
			// The remover takes a bare ID. Never let a twin on another
			// backend or a new registration take the confirmed one's place.
			const match = resolveBackendAgentTarget(app.agents, app.projects, target.agent.id);
			if (!row.agent || match.kind !== "match" ||
				!sameAgentRemovalTarget(match.agent, agentRemovalRegistrationIdentity(target.agent.app))) return;
		} else if (row.agent) return;
		const prefs = useWorkListChoices.getState();
		const latest = useAgentAttention.getState();
		const states = listedDisplayStates(latest);
		const nowMs = Date.now();
		const wanted = workTurnReads(current, prefs, states, nowMs, app, latest);
		const facts = {
			nowMs,
			turns: confirmedTurns(wanted, workTurnVerdicts(), completed),
			unfinished: unfinishedAgents(useAgentUnfinished.getState()),
		};
		const finished = isFinishedWorkRow(row, prefs, states, collectActiveLeadKeys(current, prefs, states, facts), facts);
		return finished ? { read: wanted.get(row.key) } : undefined;
	};
	/** Ask the Chat itself once more: the feed can miss a turn that was cut
	 * off, and a cloud turn may still run. A failed read rejects. */
	const stillFinished = async (target: WorkRow) => {
		const listed = listedFinished(target);
		if (!listed) return false;
		if (listed.read === false || listed.read?.kind !== "chat") return true;
		if ((await listed.read.read()) === true) return !!listedFinished(target);
		forgetTurn(target.key);
		return false;
	};
	return { view, projected, projectOf, nameOf, stillFinished };
}
