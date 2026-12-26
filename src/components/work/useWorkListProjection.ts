import { useCallback, useMemo } from "react";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTitle } from "@/lib/agents/agentTitle";
import { workRowName } from "@/lib/work/conversationList";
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
			}),
		[rows, every, choices, view, projectOf, connectionOf, nameOf, displayStates],
	);

	return { view, projected, projectOf, nameOf };
}
