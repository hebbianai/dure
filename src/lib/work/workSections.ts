import { projectIndexFor, type ProjectPathRecord } from "@/lib/spaces/projectIndex";
import { repositoryNameHint } from "@/lib/spaces/repositoryNameHint";
import { folderDeclined, rowQuestions, unconfirmedWaits, type WorkConversationRow } from "@/lib/work/conversationList";

/** A row keeps its backend-qualified key even when the agent has no pane.
 * The marks apply only to the message and, for a declined folder, the start the person acted on. */
export type WorkListChoices = {
	sections: Readonly<Record<string, string>>;
	hidden: Readonly<Record<string, string>>;
	unread: Readonly<Record<string, string>>;
	/** The groups the person folded, by `WorkGroup.key`. */
	folded: Readonly<Record<string, string>>;
};

export const noChoices: WorkListChoices = { sections: {}, hidden: {}, unread: {}, folded: {} };

/** What groups a row the person gave no section: its agent's project. */
export interface WorkRowProject {
	id: string;
	name: string;
	/** What tells this project from another of the same name. */
	hint?: string;
}

/** The project that stands for `projectId`'s repository in every list (its
 * first registered copy), so a server's copy and this computer's are one
 * group, as they are one repository in Spaces. A shared name never joins two. */
export function repositoryProject(
	projects: readonly (ProjectPathRecord & { name: string })[],
	projectId: string | undefined,
	sshHosts?: readonly { readonly id: string; readonly name: string }[],
): WorkRowProject | undefined {
	if (projectId === undefined) return undefined;
	const index = projectIndexFor(projects);
	const project = index.byId.get(index.repositoryId(projectId));
	if (!project) return undefined;
	const hint = sshHosts ? repositoryNameHint(project.id, projects, sshHosts) : undefined;
	return { id: project.id, name: project.name, ...(hint ? { hint } : {}) };
}

/** The rows under one heading: the ones the person pinned, a section the
 * person made, the agents of one project, or the conversations whose project
 * this app doesn't know. */
export interface WorkGroup<R> {
	key: string;
	/** A section's or a project's name; absent for the pinned ones and where
	 * the project isn't known. */
	name?: string;
	/** What tells a project heading from another of the same name. */
	hint?: string;
	/** The person made it. */
	section: boolean;
	/** The rows the person pinned, in the order they pinned them. */
	pinned?: true;
	rows: readonly R[];
	/** The rows that stand under their lead, the row before them. */
	under: ReadonlySet<string>;
}

/** Each lead with the agents it manages right after it, the leads first.
 * The rest keep their order. An agent whose lead stands in another group
 * stays here, on its own. */
export function leadsFirst<R extends WorkConversationRow>(rows: readonly R[]): Pick<WorkGroup<R>, "rows" | "under"> {
	const held = new Set(rows.map((row) => row.key));
	const workers = new Map<string, R[]>();
	const tops: R[] = [];
	for (const row of rows) {
		const lead = row.child?.lead ?? row.agent?.lead;
		if (lead !== undefined && lead !== row.key && held.has(lead)) workers.set(lead, [...(workers.get(lead) ?? []), row]);
		else tops.push(row);
	}
	const leads = (row: R) => workers.has(row.key) || row.agent?.leads === true;
	const placed = new Set<R>();
	const under = new Set<string>();
	const place = (row: R, below: boolean) => {
		if (placed.has(row)) return;
		placed.add(row);
		if (below) under.add(row.key);
		for (const worker of workers.get(row.key) ?? []) place(worker, true);
	};
	for (const row of [...tops.filter(leads), ...tops.filter((row) => !leads(row))]) place(row, false);
	// Two that manage each other have no top: they stay, in their order.
	for (const row of rows) place(row, false);
	return { rows: [...placed], under };
}

export type WorkListChange =
	| { operation: "move"; section: string }
	| { operation: "ungroup" | "hide" | "restore" | "read" | "unread" };

export function sectionName(value: unknown): string | undefined {
	if (typeof value !== "string") return undefined;
	const name = value.trim().normalize("NFC");
	if (!name || name.length > 80 || [...name].some((c) => c < " " || c === "\x7f")) return undefined;
	return name;
}

type LatestMessage = readonly [conversation: string, seq: number] | undefined;

function latest({ direct }: WorkConversationRow): LatestMessage {
	return direct && [direct.conversation, direct.newest.seq];
}

function stamp(message: LatestMessage): string {
	return message ? JSON.stringify(message) : "no-message";
}

/** An ended start can be replaced without changing its first message. */
function hideStamp(row: WorkConversationRow): string {
	const message = stamp(latest(row));
	const start = row.direct?.failedStart;
	return start?.stage === "folder_not_trusted" ? `${message}@${start.startFailedAtMs}` : message;
}

/** The message a hide mark is of, without the start it may name. */
export function hiddenMessage(mark: string): string {
	return mark.replace(/@\d+$/, "");
}

/** The team store can check a saved hide even before Work loads the row. */
export function hiddenAt(mark: string | ReadonlySet<string> | undefined, attention: boolean, message: LatestMessage): boolean {
	if (attention || mark === undefined) return false;
	const current = stamp(message);
	return typeof mark === "string" ? mark === current : mark.has(current);
}

export function rowChoices(row: WorkConversationRow, choices: WorkListChoices) {
	const { key, agent, direct } = row;
	const message = latest(row);
	const declined = folderDeclined(direct);
	const mark = choices.hidden[key];
	// A mark that names a start was made on a declined one. It says so until the start is read again.
	const markedDeclined = !agent && !direct?.failedStart && mark !== undefined
		&& mark !== stamp(message) && hiddenMessage(mark) === stamp(message);
	// An agent that never ran can't take unsent words, so they must not hold a declined row.
	const unsentHolds = direct?.notSent && !markedDeclined;
	// A message of which nobody knows whether it arrived must not stay unseen
	// (#4301) while its agent could take it: a stopped one's row holds nothing.
	const unconfirmed = unconfirmedWaits(agent, direct);
	const attention = agent?.needsPerson || row.unlistedNeedsPerson || (!declined && (row.startWaits || unsentHolds)) || rowQuestions(row) > 0 || unconfirmed;
	// A phone's cached conversation, or the desktop's after a restart, has no failure annotation yet.
	const cached = !agent && direct && !direct.failedStart && mark !== undefined;
	return {
		section: choices.sections[key],
		// A mark without a start was made before the row knew of one.
		hidden: declined ? !attention && !agent && (mark === hideStamp(row) || mark === stamp(message))
			: hiddenAt(cached ? hiddenMessage(mark) : mark, attention, message),
		canHide: !attention,
		markedUnread: choices.unread[key] === stamp(message),
	};
}

/** Questions and unread messages stay at the top, out of their group. The
 * rest stands in groups: the agents the person pinned, in the order they
 * were pinned, the person's sections by name, then each project by name
 * with its agents, then the conversations of no known project. A row is in
 * one place only: pinned, else its section if the person gave it one, else
 * its project. A pin or a move out of a search result makes that row
 * visible. `rows` is all of it in that order; search keeps its own. */
export function organizeWorkRows<R extends WorkConversationRow>(
	list: { rows: readonly R[]; every: readonly R[] },
	choices: WorkListChoices,
	projectOf: (row: R) => WorkRowProject | undefined = () => undefined,
) {
	const listed = new Set(list.rows.map((row) => row.key));
	const pins: R[] = [];
	const urgent: R[] = [];
	const hidden: R[] = [];
	const sections = new Map<string, R[]>();
	const projects = new Map<string, { name?: string; hint?: string; rows: R[] }>();
	for (const row of list.every) {
		const { section, markedUnread, hidden: hide } = rowChoices(row, choices);
		if (section && !sections.has(section)) sections.set(section, []);
		if (hide) hidden.push(row);
		else if (row.waits || markedUnread) urgent.push(row);
		else if (row.agent?.pinned !== undefined) pins.push(row);
		else if (section) sections.get(section)?.push(row);
		else if (listed.has(row.key)) {
			const project = projectOf(row);
			const key = projectGroupKey(project);
			const group = projects.get(key) ?? {
				name: project?.name,
				...(project?.hint ? { hint: project.hint } : {}),
				rows: [],
			};
			group.rows.push(row);
			projects.set(key, group);
		}
	}
	const names = [...sections.keys()].sort((a, b) => a.localeCompare(b));
	const groups: WorkGroup<R>[] = [];
	if (pins.length) {
		pins.sort((a, b) => (a.agent?.pinned ?? 0) - (b.agent?.pinned ?? 0));
		groups.push({ key: PINNED_GROUP, section: false, pinned: true, rows: pins, under: new Set() });
	}
	for (const name of names) {
		const rows = sections.get(name);
		if (rows?.length) groups.push({ key: `section:${name}`, name, section: true, ...leadsFirst(rows) });
	}
	const byName = [...projects].sort(
		([a, one], [b, other]) =>
			Number(a === OTHER_GROUP) - Number(b === OTHER_GROUP) ||
			(one.name ?? "").localeCompare(other.name ?? "") ||
			(one.hint ?? "").localeCompare(other.hint ?? ""),
	);
	for (const [key, { name, hint, rows }] of byName) {
		groups.push({ key, name, ...(hint ? { hint } : {}), section: false, ...leadsFirst(rows) });
	}
	return { rows: [...urgent, ...groups.flatMap((group) => group.rows)], urgent, groups, hidden, names };
}

/** The group of the conversations whose project this app doesn't know. */
const OTHER_GROUP = "other";
/** The group of the rows the person pinned. */
const PINNED_GROUP = "pinned";

/** The key of a project's group; of the last group without one. */
function projectGroupKey(project: WorkRowProject | undefined): string {
	return project ? `project:${project.id}` : OTHER_GROUP;
}

/** What a row dropped on a group changes: on a section it isn't in, it
 * joins it; on its own project's group, it leaves its section. Nothing on
 * another project's group: a row's project is a fact, not a choice. */
export function groupDropChange<R extends WorkConversationRow>(
	row: R,
	choices: WorkListChoices,
	group: Pick<WorkGroup<R>, "key" | "name" | "section">,
	projectOf: (row: R) => WorkRowProject | undefined = () => undefined,
): WorkListChange | undefined {
	const { section } = rowChoices(row, choices);
	if (group.section) return group.name === undefined || group.name === section ? undefined : { operation: "move", section: group.name };
	return section !== undefined && group.key === projectGroupKey(projectOf(row)) ? { operation: "ungroup" } : undefined;
}

/** Where a row stands in the list, for a surface that says the list in
 * words: at the top since it waits, under a group's heading, or not in the
 * list (hidden, or left to search). `key` is the group's own (the one its
 * fold has): two projects of one name are two groups. */
export type WorkRowPlace =
	| { readonly kind: "waiting" | "pinned" | "other" | "not_shown" }
	| { readonly kind: "section" | "project"; readonly key: string; readonly name: string };

/** Every row with its place, in the list's order: what waits, then group by
 * group, then the rows the list doesn't show. */
export function placedWorkRows<R extends WorkConversationRow>(
	list: { rows: readonly R[]; every: readonly R[] },
	choices: WorkListChoices,
	projectOf?: (row: R) => WorkRowProject | undefined,
): { row: R; place: WorkRowPlace }[] {
	const { urgent, groups } = organizeWorkRows(list, choices, projectOf);
	const placed = [
		...urgent.map((row) => ({ row, place: { kind: "waiting" } as WorkRowPlace })),
		...groups.flatMap(({ key, name, section, pinned: pins, rows }) => {
			const place: WorkRowPlace = pins
				? { kind: "pinned" }
				: name === undefined
					? { kind: "other" }
					: { kind: section ? "section" : "project", key, name };
			return rows.map((row) => ({ row, place }));
		}),
	];
	const shown = new Set(placed.map(({ row }) => row.key));
	const rest = list.every.filter((row) => !shown.has(row.key));
	return [...placed, ...rest.map((row) => ({ row, place: { kind: "not_shown" } as WorkRowPlace }))];
}

/** Folds a group under its heading, or opens it again. */
export function withGroupFolded(choices: WorkListChoices, key: string, folded: boolean): WorkListChoices {
	if ((choices.folded[key] !== undefined) === folded) return choices;
	const next = { ...choices.folded };
	if (folded) next[key] = "1";
	else delete next[key];
	return { ...choices, folded: next };
}

/** New section and Move to both set one membership. A section has no
 * independent lifetime once its last conversation leaves. */
export function changeRow(choices: WorkListChoices, row: WorkConversationRow, change: WorkListChange): WorkListChoices {
	const { key } = row;
	const { operation } = change;
	if (operation === "hide" && !rowChoices(row, choices).canHide) {
		throw new Error("This conversation needs your attention before it can be hidden.");
	}
	const field = operation === "move" || operation === "ungroup" ? "sections"
		: operation === "hide" || operation === "restore" ? "hidden" : "unread";
	const value = operation === "move" ? sectionName(change.section)
		: operation === "hide" ? hideStamp(row) : operation === "unread" ? stamp(latest(row)) : undefined;
	if (operation === "move" && !value) throw new Error("Enter a section name of 1 to 80 characters.");
	if (choices[field][key] === value) return choices;
	const next = { ...choices[field] };
	if (value === undefined) delete next[key];
	else next[key] = value;
	return { ...choices, [field]: next };
}
