// What the Channels view says of a workspace whose host was put back from an
// older copy (D0 4.1 rule 4): one line a change it lost, by the names this
// app had for the people in it, and what may be done about each here.
import type {
	TeamLostChange,
	TeamNamed,
	TeamOwnAgain,
	TeamOwnChange,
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
	canInvite = manages,
): LostLine[] {
	return restored.lost.map((lost, index) => ({
		key: `${index}:${lost.kind}:${lost.person.principal}`,
		id: restoreIds({ lost: [lost] })[0] ?? "",
		text: LOST_TEXT[lost.kind],
		values: {
			person: personLabel(lost.person),
			by: lost.by ? byLabel(lost.by) : "",
		},
		...(manages && lost.action && (lost.action !== "invite" || canInvite)
			? { action: { kind: lost.action, person: lost.person } }
			: {}),
	}));
}

/** What a notice that is not a lost change is put away by. */
const CANNOT_TELL = "status:cannot-tell";
const SENDING = "status:sending";
const NOT_AN_OWNER = "status:not-an-owner";
const OWN_UNREAD = "status:own-unread";
const NO_OWNER_LEFT = "status:no-owner-left";

/** What puts away one of the person's own changes in the notice. */
const ownId = (change: TeamOwnChange) => `own:${change.kind}:${change.person.principal}`;

/** What a restore notice shows on this device: the lost changes and the
 * states it tells of that were not put away here, the lines with an action
 * first. Nothing where all of it was put away. */
export interface ShownRestore {
	lines: LostLine[];
	cannotTell: boolean;
	sending: boolean;
	/** What the person may sign again of their own changes, as far as it was
	 * not put away. */
	own?: TeamOwnAgain;
	noOwnerLeft: boolean;
	/** Everything it tells of now, by what puts each away. */
	ids: string[];
}

export function shownRestore(
	restored: TeamRestored,
	manages: boolean,
	putAway: readonly string[],
	canInvite = manages,
): ShownRestore | undefined {
	const away = new Set(putAway);
	const all = lostLines(restored, manages, canInvite);
	const lines = all.filter((line) => !away.has(line.id));
	const ordered = [
		...lines.filter((line) => line.action),
		...lines.filter((line) => !line.action),
	];
	const cannotTell = restored.cannotTell === true && !away.has(CANNOT_TELL);
	const sending = restored.sending === true && !away.has(SENDING);
	const own = shownOwn(restored.own, away);
	const noOwnerLeft = restored.noOwnerLeft === true && !away.has(NO_OWNER_LEFT);
	if (!ordered.length && !cannotTell && !sending && !own && !noOwnerLeft) return undefined;
	return {
		lines: ordered,
		cannotTell,
		sending,
		...(own ? { own } : {}),
		noOwnerLeft,
		ids: restoreIds(restored),
	};
}

/** The person's own changes the notice tells of, without those put away. */
function shownOwn(own: TeamOwnAgain | undefined, away: ReadonlySet<string>): TeamOwnAgain | undefined {
	switch (own?.state) {
		case "sign": {
			// What they may sign stays until it is signed: the command signs
			// all of it, so the sheet lists all of it (the review of PR 4).
			const cannot = own.cannot.filter((one) => !away.has(ownId(one.change)));
			return own.changes.length || cannot.length ? { state: "sign", changes: own.changes, cannot } : undefined;
		}
		case "notAnOwner":
			return away.has(NOT_AN_OWNER) ? undefined : own;
		case "unread":
			return away.has(OWN_UNREAD) ? undefined : own;
		default:
			return undefined;
	}
}

/** Everything a people answer tells of a host that went back, by what puts
 * each away; nothing where it tells nothing. What was put away and is no
 * longer told is forgotten (`restoreNoticeStore`'s `told`), so a change lost
 * once more, or a state that comes again, is new (K2's review). */
export function restoreIds(restored: TeamRestored | undefined): string[] {
	if (!restored) return [];
	const own = restored.own;
	return [
		...restored.lost.map((lost) => `${lost.kind}:${lost.person.principal}`),
		...(restored.cannotTell ? [CANNOT_TELL] : []),
		...(restored.sending ? [SENDING] : []),
		...(own?.state === "sign" ? own.cannot.map((one) => ownId(one.change)) : []),
		...(own?.state === "notAnOwner" ? [NOT_AN_OWNER] : []),
		...(own?.state === "unread" ? [OWN_UNREAD] : []),
		...(restored.noOwnerLeft ? [NO_OWNER_LEFT] : []),
	];
}

/** The one sentence under the heading that says where things stand: what
 * this app gives the host, and that who is in may be out of date until then;
 * never after the lost changes, which are another history's and are never
 * what is given. */
export function restoreStatus(shown: ShownRestore, outOfDate: boolean): string | undefined {
	if (shown.sending) return outOfDate ? "team.restore.sendingOutOfDate" : "team.restore.sending";
	return outOfDate ? "team.restore.outOfDate" : undefined;
}

/** Whether someone who is no owner is told that an owner can make the
 * changes again: only where some could be. */
export function tellsAnOwnerCan(
	restored: TeamRestored,
	owner: boolean,
): boolean {
	return !owner && restored.lost.some((lost) => lost.action !== undefined);
}
