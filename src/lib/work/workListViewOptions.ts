import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import {
	collectActiveLeadKeys,
	isFinishedWorkRow,
	type WorkFinishFacts,
} from "@/lib/work/finishedAgents";
import { workRowUnfinishedKey } from "@/lib/work/unfinishedKey";
import {
	leadsFirst,
	rowChoices,
	sectionName,
	type WorkGroup,
	type WorkListChoices,
	type WorkRowProject,
} from "@/lib/work/workSections";
import type { Agent, Project } from "@/types";

export type WorkListOrganizeBy = "project" | "connection" | "list";
export type WorkListSortBy = "recent" | "name";
export type WorkListFilterBy = "all" | "attention" | "working" | "unread";
export type WorkListBandKey = "pinned" | "projects" | "connections" | "recents";

export interface WorkListSectionVisibility {
	readonly pinned: boolean;
	readonly groups: boolean;
	readonly recents: boolean;
}

export interface WorkListViewOptions {
	readonly organizeBy: WorkListOrganizeBy;
	readonly sortBy: WorkListSortBy;
	readonly filterBy: WorkListFilterBy;
	readonly showSections: WorkListSectionVisibility;
	readonly showPreviews: boolean;
	readonly bandFolded: Readonly<Partial<Record<WorkListBandKey, true>>>;
	readonly customSections: readonly string[];
}

export const DEFAULT_WORK_LIST_VIEW_OPTIONS: WorkListViewOptions = {
	organizeBy: "project",
	sortBy: "recent",
	filterBy: "all",
	showSections: {
		pinned: true,
		groups: true,
		recents: false,
	},
	showPreviews: true,
	bandFolded: {},
	customSections: [],
};

const ORGANIZE_VALUES: ReadonlySet<WorkListOrganizeBy> = new Set([
	"project",
	"connection",
	"list",
]);
const SORT_VALUES: ReadonlySet<WorkListSortBy> = new Set(["recent", "name"]);
const FILTER_VALUES: ReadonlySet<WorkListFilterBy> = new Set([
	"all",
	"attention",
	"working",
	"unread",
]);
const BAND_KEYS: readonly WorkListBandKey[] = [
	"pinned",
	"projects",
	"connections",
	"recents",
];

/** Normalizes arbitrary persisted data into a valid `WorkListViewOptions` snapshot. */
export function sanitizeWorkListViewOptions(raw: unknown): WorkListViewOptions {
	const doc = asRecord(raw);
	if (!doc) return DEFAULT_WORK_LIST_VIEW_OPTIONS;

	const organizeBy =
		typeof doc.organizeBy === "string" &&
		ORGANIZE_VALUES.has(doc.organizeBy as WorkListOrganizeBy)
			? (doc.organizeBy as WorkListOrganizeBy)
			: DEFAULT_WORK_LIST_VIEW_OPTIONS.organizeBy;

	const sortBy =
		typeof doc.sortBy === "string" &&
		SORT_VALUES.has(doc.sortBy as WorkListSortBy)
			? (doc.sortBy as WorkListSortBy)
			: DEFAULT_WORK_LIST_VIEW_OPTIONS.sortBy;

	const filterBy =
		typeof doc.filterBy === "string" &&
		FILTER_VALUES.has(doc.filterBy as WorkListFilterBy)
			? (doc.filterBy as WorkListFilterBy)
			: DEFAULT_WORK_LIST_VIEW_OPTIONS.filterBy;

	const sectionsDoc = asRecord(doc.showSections);
	const showSections: WorkListSectionVisibility = {
		pinned:
			typeof sectionsDoc?.pinned === "boolean"
				? sectionsDoc.pinned
				: DEFAULT_WORK_LIST_VIEW_OPTIONS.showSections.pinned,
		groups:
			typeof sectionsDoc?.groups === "boolean"
				? sectionsDoc.groups
				: DEFAULT_WORK_LIST_VIEW_OPTIONS.showSections.groups,
		recents:
			typeof sectionsDoc?.recents === "boolean"
				? sectionsDoc.recents
				: DEFAULT_WORK_LIST_VIEW_OPTIONS.showSections.recents,
	};

	const showPreviews =
		typeof doc.showPreviews === "boolean"
			? doc.showPreviews
			: DEFAULT_WORK_LIST_VIEW_OPTIONS.showPreviews;

	const foldedDoc = asRecord(doc.bandFolded);
	const bandFolded: Partial<Record<WorkListBandKey, true>> = {};
	if (foldedDoc) {
		for (const band of BAND_KEYS) {
			if (foldedDoc[band] === true) bandFolded[band] = true;
		}
	}

	const seen = new Set<string>();
	const customSections: string[] = [];
	if (Array.isArray(doc.customSections)) {
		for (const entry of doc.customSections) {
			const clean = sectionName(entry);
			if (clean && !seen.has(clean)) {
				seen.add(clean);
				customSections.push(clean);
			}
		}
	}

	return {
		organizeBy,
		sortBy,
		filterBy,
		showSections,
		showPreviews,
		bandFolded,
		customSections,
	};
}

export function hasActiveWorkListFilter(view: WorkListViewOptions): boolean {
	return view.filterBy !== "all";
}

/** True when any layout, sort, filter, section visibility, or preview choice
 * differs from the defaults (used to enable Reset without wiping custom sections). */
export function hasCustomWorkListView(view: WorkListViewOptions): boolean {
	return (
		view.organizeBy !== DEFAULT_WORK_LIST_VIEW_OPTIONS.organizeBy ||
		view.sortBy !== DEFAULT_WORK_LIST_VIEW_OPTIONS.sortBy ||
		view.filterBy !== DEFAULT_WORK_LIST_VIEW_OPTIONS.filterBy ||
		view.showSections.pinned !==
			DEFAULT_WORK_LIST_VIEW_OPTIONS.showSections.pinned ||
		view.showSections.groups !==
			DEFAULT_WORK_LIST_VIEW_OPTIONS.showSections.groups ||
		view.showSections.recents !==
			DEFAULT_WORK_LIST_VIEW_OPTIONS.showSections.recents ||
		view.showPreviews !== DEFAULT_WORK_LIST_VIEW_OPTIONS.showPreviews
	);
}

export function resetWorkListViewOptions(
	view: WorkListViewOptions,
): WorkListViewOptions {
	return {
		...DEFAULT_WORK_LIST_VIEW_OPTIONS,
		customSections: view.customSections,
	};
}

export interface WorkRowConnection {
	readonly key: string;
	readonly name: string;
	readonly kind: "local" | "server";
}

type ConnectionWorkRow = WorkConversationRow & {
	readonly agent?: WorkConversationRow["agent"] & { readonly app?: Agent };
};

/** Resolves the computer/connection group for a Work row, matching the
 * local/SSH host resolution used in hover cards and About. */
export function workRowConnection(
	row: ConnectionWorkRow,
	projects: readonly Pick<Project, "id" | "sshHostId">[],
	sshHosts: readonly { readonly id: string; readonly name: string }[],
): WorkRowConnection {
	const agent = row.agent?.app;
	const project = agent
		? projects.find((each) => each.id === agent.projectId)
		: undefined;
	const profile =
		(agent ? agentManagerBackendProfileId(agent) : undefined) ??
		row.agent?.profile ??
		row.direct?.source.profile;
	const remoteId =
		project?.sshHostId ??
		(profile && profile !== LOCAL_BACKEND_PROFILE ? profile : undefined);

	if (remoteId) {
		const hostName =
			sshHosts.find((host) => host.id === remoteId)?.name ?? remoteId;
		return {
			key: `connection:ssh:${remoteId}`,
			name: hostName,
			kind: "server",
		};
	}
	return {
		key: `connection:${LOCAL_BACKEND_PROFILE}`,
		name: t("common.backend.thisComputer"),
		kind: "local",
	};
}

type WorkListGroupKind =
	| "pinned"
	| "section"
	| "project"
	| "connection"
	| "recents"
	| "other";

export interface WorkProjectedGroup<R> extends WorkGroup<R> {
	readonly kind: WorkListGroupKind;
	readonly remote?: boolean;
	/** Empty custom sections created from the organize menu can be removed directly. */
	readonly removable?: boolean;
}

interface WorkProjectedBand<R> {
	readonly key: "projects" | "connections";
	readonly groups: readonly WorkProjectedGroup<R>[];
}

export interface WorkProjectedView<R> {
	readonly urgent: readonly R[];
	readonly under: ReadonlySet<string>;
	readonly pinnedGroup?: WorkProjectedGroup<R>;
	readonly sectionGroups: readonly WorkProjectedGroup<R>[];
	readonly groupedBand?: WorkProjectedBand<R>;
	readonly recentsGroup?: WorkProjectedGroup<R>;
	readonly finished: readonly R[];
	readonly hidden: readonly R[];
	readonly sectionNames: readonly string[];
	readonly headed: boolean;
	readonly showGroupedBandHeader: boolean;
	readonly totalBeforeFilter: number;
	readonly visibleCount: number;
	readonly collapsibleGroupKeys: readonly string[];
}

const OTHER_GROUP = "other";
const PINNED_GROUP = "pinned";
const RECENTS_GROUP = "recents";

function projectGroupKey(project: WorkRowProject | undefined): string {
	return project ? `project:${project.id}` : OTHER_GROUP;
}

function rowMatchesFilter(
	row: WorkConversationRow,
	markedUnread: boolean,
	filterBy: WorkListFilterBy,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
): boolean {
	switch (filterBy) {
		case "all":
			return true;
		case "attention":
			return row.waits || markedUnread;
		case "working": {
			const state = row.agent ? displayStates[row.agent.id] : undefined;
			return state === "working" || state === "connecting";
		}
		case "unread":
			return (row.direct?.unread ?? 0) > 0 || (row.teammateQuestions ?? 0) > 0 || markedUnread;
	}
}

/** Projects the Work conversation list into Codex-style sidebar bands while
 * preserving Dure's attention, pinning, section, lead/worker, and hidden contracts. */
export function projectWorkListView<R extends WorkConversationRow>({
	list,
	choices,
	view,
	projectOf = () => undefined,
	connectionOf,
	nameOf = (row) => row.key,
	displayStates = {},
	finish,
}: {
	readonly finish?: WorkFinishFacts;
	readonly list: { readonly rows: readonly R[]; readonly every: readonly R[] };
	readonly choices: WorkListChoices;
	readonly view: WorkListViewOptions;
	readonly projectOf?: (row: R) => WorkRowProject | undefined;
	readonly connectionOf?: (row: R) => WorkRowConnection;
	readonly nameOf?: (row: R) => string;
	readonly displayStates?: Readonly<
		Record<string, AgentDisplayState | undefined>
	>;
}): WorkProjectedView<R> {
	const listed = new Set(list.rows.map((row) => row.key));
	const sortRows = (rows: readonly R[]): R[] => {
		if (view.sortBy !== "name") return [...rows];
		return [...rows].sort(
			(a, b) =>
				nameOf(a).localeCompare(nameOf(b), undefined, {
					sensitivity: "base",
				}) || a.key.localeCompare(b.key),
		);
	};

	// Keep the lead with a child that needs the person, once, without
	// making the lead itself count as waiting.
	const waitingLeads = new Set(list.rows.flatMap((row) =>
		row.child?.lead && rowMatchesFilter(row, rowChoices(row, choices).markedUnread, view.filterBy, displayStates)
			? [row.child.lead] : [],
	));
	const urgent: R[] = [];
	const pins: R[] = [];
	const finished: R[] = [];
	const hidden: R[] = [];
	const sections = new Map<string, R[]>();
	const projects = new Map<
		string,
		{ name?: string; hint?: string; rows: R[] }
	>();
	const connections = new Map<
		string,
		{ name: string; kind: "local" | "server"; rows: R[] }
	>();
	const ungroupedRecents: R[] = [];
	const allNonUrgentMatched: R[] = [];
	const knownSectionNames = new Set<string>(view.customSections);
	const activeLeadKeys = collectActiveLeadKeys(
		list.every,
		choices,
		displayStates,
		finish,
	);

	let totalBeforeFilter = 0;

	const showGrouped =
		view.organizeBy !== "list" && view.showSections.groups;
	const showPrimaryRecents =
		view.organizeBy === "list" || !view.showSections.groups;

	for (const row of list.every) {
		const { section, markedUnread, hidden: hide } = rowChoices(row, choices);
		if (section) {
			knownSectionNames.add(section);
			if (!sections.has(section)) sections.set(section, []);
		}
		if (hide) {
			hidden.push(row);
			continue;
		}
		const isUrgent = row.waits || markedUnread;
		const isPinned = row.agent?.pinned !== undefined;
		const isFinished = isFinishedWorkRow(
			row,
			choices,
			displayStates,
			activeLeadKeys,
			finish,
		);
		const unfinishedKey = workRowUnfinishedKey(row);
		const isUnfinished = Boolean(
			unfinishedKey !== undefined && finish?.unfinished?.[unfinishedKey],
		);
		const included =
			isUrgent ||
			isPinned ||
			Boolean(section) ||
			listed.has(row.key) ||
			isFinished ||
			isUnfinished ||
			activeLeadKeys.has(row.key);
		if (!included) continue;

		totalBeforeFilter += 1;
		if (!rowMatchesFilter(row, markedUnread, view.filterBy, displayStates)) {
			continue;
		}

		if (isUrgent || waitingLeads.has(row.key)) {
			urgent.push(row);
			continue;
		}

		if (isFinished) {
			finished.push(row);
			continue;
		}

		allNonUrgentMatched.push(row);

		if (view.showSections.pinned && isPinned) {
			pins.push(row);
			continue;
		}

		if (view.organizeBy !== "list" && section) {
			sections.get(section)?.push(row);
			continue;
		}

		if (showGrouped && view.organizeBy === "project") {
			const project = projectOf(row);
			const key = projectGroupKey(project);
			const bucket = projects.get(key) ?? {
				name: project?.name,
				...(project?.hint ? { hint: project.hint } : {}),
				rows: [],
			};
			bucket.rows.push(row);
			projects.set(key, bucket);
		} else if (showGrouped && view.organizeBy === "connection") {
			const conn = connectionOf
				? connectionOf(row)
				: {
						key: `connection:${LOCAL_BACKEND_PROFILE}`,
						name: t("common.backend.thisComputer"),
						kind: "local" as const,
					};
			const bucket = connections.get(conn.key) ?? {
				name: conn.name,
				kind: conn.kind,
				rows: [],
			};
			bucket.rows.push(row);
			connections.set(conn.key, bucket);
		} else {
			ungroupedRecents.push(row);
		}
	}

	const sectionNames = [...knownSectionNames].sort((a, b) =>
		a.localeCompare(b),
	);

	let pinnedGroup: WorkProjectedGroup<R> | undefined;
	if (pins.length > 0) {
		const orderedPins =
			view.sortBy === "name"
				? sortRows(pins)
				: [...pins].sort(
						(a, b) => (a.agent?.pinned ?? 0) - (b.agent?.pinned ?? 0),
					);
		pinnedGroup = {
			key: PINNED_GROUP,
			kind: "pinned",
			section: false,
			pinned: true,
			rows: orderedPins,
			under: new Set(),
		};
	}

	const sectionGroups: WorkProjectedGroup<R>[] = [];
	if (view.organizeBy !== "list") {
		for (const name of sectionNames) {
			const rows = sections.get(name) ?? [];
			const isExplicitEmpty =
				rows.length === 0 &&
				view.filterBy === "all" &&
				view.customSections.includes(name);
			if (rows.length > 0) {
				sectionGroups.push({
					key: `section:${name}`,
					kind: "section",
					name,
					section: true,
					...leadsFirst(sortRows(rows)),
				});
			} else if (isExplicitEmpty) {
				sectionGroups.push({
					key: `section:${name}`,
					kind: "section",
					name,
					section: true,
					removable: true,
					rows: [],
					under: new Set(),
				});
			}
		}
	}

	let groupedBand: WorkProjectedBand<R> | undefined;
	if (showGrouped && view.organizeBy === "project" && projects.size > 0) {
		const orderedProjects = [...projects].sort(
			([a, one], [b, other]) =>
				Number(a === OTHER_GROUP) - Number(b === OTHER_GROUP) ||
				(one.name ?? "").localeCompare(other.name ?? "") ||
				(one.hint ?? "").localeCompare(other.hint ?? ""),
		);
		groupedBand = {
			key: "projects",
			groups: orderedProjects.map(([key, { name, hint, rows }]) => ({
				key,
				kind: key === OTHER_GROUP ? "other" : "project",
				name,
				...(hint ? { hint } : {}),
				section: false,
				...leadsFirst(sortRows(rows)),
			})),
		};
	} else if (
		showGrouped &&
		view.organizeBy === "connection" &&
		connections.size > 0
	) {
		const orderedConnections = [...connections].sort(
			([, one], [, other]) =>
				Number(one.kind !== "local") - Number(other.kind !== "local") ||
				one.name.localeCompare(other.name),
		);
		groupedBand = {
			key: "connections",
			groups: orderedConnections.map(([key, { name, kind, rows }]) => ({
				key,
				kind: "connection",
				name,
				remote: kind === "server",
				section: false,
				...leadsFirst(sortRows(rows)),
			})),
		};
	}

	let recentsGroup: WorkProjectedGroup<R> | undefined;
	if (showPrimaryRecents && ungroupedRecents.length > 0) {
		recentsGroup = {
			key: RECENTS_GROUP,
			kind: "recents",
			section: false,
			rows: sortRows(ungroupedRecents),
			under: new Set(),
		};
	} else if (
		!showPrimaryRecents &&
		view.showSections.recents &&
		allNonUrgentMatched.length > 0
	) {
		// Secondary Recents band below Projects/Connections: shows flat
		// chronological access without duplicating Pinned when Pinned is visible.
		const recentRows = view.showSections.pinned
			? allNonUrgentMatched.filter((row) => row.agent?.pinned === undefined)
			: allNonUrgentMatched;
		if (recentRows.length > 0) {
			recentsGroup = {
				key: RECENTS_GROUP,
				kind: "recents",
				section: false,
				rows: sortRows(recentRows),
				under: new Set(),
			};
		}
	}

	const groupCount =
		(pinnedGroup ? 1 : 0) +
		sectionGroups.length +
		(groupedBand?.groups.length ?? 0);

	// One project with no pinned group, no custom sections, and no recents stays
	// a plain list, matching the existing Work list contract.
	const headed =
		view.organizeBy === "connection" ||
		groupCount > 1 ||
		sectionGroups.length > 0 ||
		Boolean(pinnedGroup) ||
		Boolean(recentsGroup);

	const showGroupedBandHeader = Boolean(
		groupedBand &&
			groupedBand.groups.length > 0 &&
			(groupedBand.key === "connections" ||
				groupedBand.groups.length > 1 ||
				sectionGroups.length > 0 ||
				Boolean(pinnedGroup) ||
				Boolean(recentsGroup)),
	);

	const collapsibleGroupKeys: string[] = [];
	if (headed) {
		if (pinnedGroup) collapsibleGroupKeys.push(pinnedGroup.key);
		for (const group of sectionGroups) collapsibleGroupKeys.push(group.key);
		for (const group of groupedBand?.groups ?? []) {
			collapsibleGroupKeys.push(group.key);
		}
	}

	const visibleCount =
		urgent.length +
		allNonUrgentMatched.length +
		finished.length +
		sectionGroups.filter((group) => group.rows.length === 0).length;

	const sorted = sortRows(urgent);
	const waiting = waitingLeads.size ? leadsFirst(sorted) : { rows: sorted, under: new Set<string>() };
	return {
		urgent: waiting.rows,
		under: waiting.under,
		...(pinnedGroup ? { pinnedGroup } : {}),
		sectionGroups,
		...(groupedBand ? { groupedBand } : {}),
		...(recentsGroup ? { recentsGroup } : {}),
		finished: sortRows(finished),
		hidden,
		sectionNames,
		headed,
		showGroupedBandHeader,
		totalBeforeFilter,
		visibleCount,
		collapsibleGroupKeys,
	};
}
