import { RESTING_SHOWN, type WorkConversationRow } from "@/lib/work/conversationList";

/** A row keeps its backend-qualified key even when the agent has no pane.
 * The two marks apply only to the message the person acted on. */
export type WorkListChoices = {
	sections: Readonly<Record<string, string>>;
	hidden: Readonly<Record<string, string>>;
	unread: Readonly<Record<string, string>>;
};

export const noChoices: WorkListChoices = { sections: {}, hidden: {}, unread: {} };

export type WorkListChange =
	| { operation: "move"; section: string }
	| { operation: "ungroup" | "hide" | "restore" | "read" | "unread" };

export function sectionName(value: unknown): string | undefined {
	if (typeof value !== "string") return undefined;
	const name = value.trim().normalize("NFC");
	if (!name || name.length > 80 || [...name].some((c) => c < " " || c === "\x7f")) return undefined;
	return name;
}

function latest({ direct }: WorkConversationRow): string {
	return direct ? JSON.stringify([direct.conversation, direct.newest.seq]) : "no-message";
}

export function rowChoices(row: WorkConversationRow, choices: WorkListChoices) {
	const { key, agent, direct } = row;
	const stamp = latest(row);
	const attention = agent?.needsPerson || direct?.notSent || (direct?.asking ?? 0) > 0;
	return {
		section: choices.sections[key],
		hidden: !attention && choices.hidden[key] === stamp,
		canHide: !attention,
		markedUnread: choices.unread[key] === stamp,
	};
}

/** Keep questions and unread messages at the top, even in a section.
 * A move out of a search result makes that row visible. Only the ordinary
 * ungrouped tail is shortened by "Show all". Search keeps its original order. */
export function organizeWorkRows<R extends WorkConversationRow>(
	list: { rows: readonly R[]; every: readonly R[] },
	choices: WorkListChoices,
) {
	const listed = new Set(list.rows.map((row) => row.key));
	const urgent: R[] = [];
	const ordinary: R[] = [];
	const hidden: R[] = [];
	const sections = new Map<string, R[]>();
	for (const row of list.every) {
		const { section, markedUnread, hidden: hide } = rowChoices(row, choices);
		if (section && !sections.has(section)) sections.set(section, []);
		if (hide) hidden.push(row);
		else if (row.waits || markedUnread) urgent.push(row);
		else if (section) sections.get(section)?.push(row);
		else if (listed.has(row.key)) ordinary.push(row);
	}
	const names = [...sections.keys()].sort((a, b) => a.localeCompare(b));
	const rows = urgent;
	const headings = new Map<string, string | null>();
	for (const name of names) {
		const group = sections.get(name);
		if (!group?.length) continue;
		headings.set(group[0].key, name);
		rows.push(...group);
	}
	if (ordinary.length && headings.size) headings.set(ordinary[0].key, null);
	const shown = rows.length + Math.min(ordinary.length, RESTING_SHOWN);
	rows.push(...ordinary);
	return { rows, shown, hidden, headings, names };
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
		: operation === "hide" || operation === "unread" ? latest(row) : undefined;
	if (operation === "move" && !value) throw new Error("Enter a section name of 1 to 80 characters.");
	if (choices[field][key] === value) return choices;
	const next = { ...choices[field] };
	if (value === undefined) delete next[key];
	else next[key] = value;
	return { ...choices, [field]: next };
}
