// What the Channels view says of a workspace whose host was put back from an
// older copy (D0 4.1 rule 4): one line a change it lost, by the names this
// app had for the people in it, and what may be done about each here.
import type {
	TeamLostChange,
	TeamNamed,
	TeamRestored,
} from "@/lib/team/teamModel";

/** Who a change was made by: their display name, or their handle. */
export function byLabel(named: TeamNamed): string {
	return named.name ?? `@${named.handle}`;
}

/** Who a change is about: their display name and handle, so that two of the
 * same name are told apart, or their handle alone. Never an id. */
export function personLabel(named: TeamNamed): string {
	return named.name ? `${named.name} (@${named.handle})` : `@${named.handle}`;
}

const LOST_TEXT: Record<TeamLostChange["kind"], string> = {
	removal: "team.restore.removal",
	admission: "team.restore.admission",
	leave: "team.restore.leave",
};

export interface LostLine {
	/** Unique in the list, for React. */
	key: string;
	/** The change itself, whatever its place in the list: what a question
	 * about it stays on while the list changes. */
	id: string;
	/** Its sentence's key, with `values` for it. */
	text: string;
	values: { person: string; by: string };
	/** What this person may do about it here: remove the person again, or
	 * invite them again. Only where they manage the workspace from here. */
	action?: { kind: NonNullable<TeamLostChange["action"]>; person: TeamNamed };
}

/** One line a lost change, in the order the log had them. */
export function lostLines(
	restored: TeamRestored,
	manages: boolean,
): LostLine[] {
	return restored.lost.map((lost, index) => ({
		key: `${index}:${lost.kind}:${lost.person.principal}`,
		id: `${lost.kind}:${lost.person.principal}`,
		text: LOST_TEXT[lost.kind],
		values: {
			person: personLabel(lost.person),
			by: lost.by ? byLabel(lost.by) : "",
		},
		...(manages && lost.action
			? { action: { kind: lost.action, person: lost.person } }
			: {}),
	}));
}

/** Whether someone who is no owner is told that an owner can make the
 * changes again: only where some could be. */
export function tellsAnOwnerCan(
	restored: TeamRestored,
	owner: boolean,
): boolean {
	return !owner && restored.lost.some((lost) => lost.action !== undefined);
}
