// What this computer judged for team chat alerts (#1631): for each
// workspace, the newest message number of each conversation whose alerts
// were decided, whether they went out or not. A catch-up after the app was
// closed, or after a watch gap, alerts only what came past it, so nothing
// alerts twice on one computer.
//
// It is this app's own bookkeeping, so it lives in its local storage, one
// entry per workspace under the app's channel: a dev build never moves the
// stable app's marks. Lost, cleared or unreadable, a workspace has no marks,
// which is a first run: every conversation is marked at its newest message
// and nothing alerts.
import { frontendAppChannel } from "@/lib/platform/appChannel";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

export type AlertMarks = ReadonlyMap<ConversationId, number>;

type MarkStorage = Pick<
	Storage,
	"getItem" | "setItem" | "removeItem" | "key" | "length"
>;

export interface AlertMarkPlace {
	storage?: MarkStorage;
	channel?: string;
}

const PREFIX = "dure.team.alertMarks.v1";

const prefixOf = (channel: string) => `${PREFIX}:${channel}:`;

function localMarkStorage(): MarkStorage | undefined {
	try {
		return globalThis.localStorage;
	} catch {
		return undefined;
	}
}

function placeOf({
	storage = localMarkStorage(),
	channel = frontendAppChannel(),
}: AlertMarkPlace) {
	return { storage, prefix: prefixOf(channel) };
}

/** A workspace's marks, or nothing when there are none to read: never
 * kept, cleared, or not readable as marks. */
export function readAlertMarks(
	organization: OrganizationId,
	place: AlertMarkPlace = {},
): AlertMarks | undefined {
	const { storage, prefix } = placeOf(place);
	try {
		const kept = storage?.getItem(prefix + organization);
		if (kept === null || kept === undefined) return undefined;
		const doc: unknown = JSON.parse(kept);
		if (typeof doc !== "object" || doc === null || Array.isArray(doc))
			return undefined;
		const marks = new Map<ConversationId, number>();
		for (const [conversation, seq] of Object.entries(doc)) {
			if (typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0)
				return undefined;
			marks.set(conversation, seq);
		}
		return marks;
	} catch {
		return undefined;
	}
}

/** Keeps a workspace's marks for the conversations it lists now, and only
 * those. A mark already kept higher stays: another window of this app may
 * have judged further. */
export function writeAlertMarks(
	organization: OrganizationId,
	marks: AlertMarks,
	listed: Iterable<ConversationId>,
	place: AlertMarkPlace = {},
): void {
	const { storage, prefix } = placeOf(place);
	const kept = readAlertMarks(organization, place);
	const next: Record<string, number> = {};
	for (const conversation of listed) {
		const seq = Math.max(
			kept?.get(conversation) ?? -1,
			marks.get(conversation) ?? -1,
		);
		if (seq >= 0) next[conversation] = seq;
	}
	try {
		storage?.setItem(prefix + organization, JSON.stringify(next));
	} catch {
		// Storage full or off: the next start is a first run, which
		// alerts nothing.
	}
}

/** Lets go the marks of every workspace this computer no longer has. */
export function pruneAlertMarks(
	joined: ReadonlySet<OrganizationId>,
	place: AlertMarkPlace = {},
): void {
	const { storage, prefix } = placeOf(place);
	if (!storage) return;
	try {
		const gone: string[] = [];
		for (let index = 0; index < storage.length; index += 1) {
			const key = storage.key(index);
			if (key?.startsWith(prefix) && !joined.has(key.slice(prefix.length)))
				gone.push(key);
		}
		for (const key of gone) storage.removeItem(key);
	} catch {
		// Best effort: what is left is pruned next time.
	}
}

/** What one window judged since it began, by workspace and conversation:
 * the marks it keeps once nothing below them still waits. */
export function createJudgedMarks() {
	const judged = new Map<OrganizationId, Map<ConversationId, number>>();
	const of = (organization: OrganizationId) => {
		let marks = judged.get(organization);
		if (!marks) {
			marks = new Map();
			judged.set(organization, marks);
		}
		return marks;
	};
	return {
		/** Its alerts were decided through `seq`. */
		judged(
			organization: OrganizationId,
			conversation: ConversationId,
			seq: number,
		) {
			const marks = of(organization);
			marks.set(conversation, Math.max(marks.get(conversation) ?? 0, seq));
		},
		/** A message let go before it was decided: a catch-up reads it
		 * again. */
		undecided(
			organization: OrganizationId,
			conversation: ConversationId,
			seq: number,
		) {
			const marks = judged.get(organization);
			const held = marks?.get(conversation);
			if (marks && held !== undefined && held >= seq)
				marks.set(conversation, seq - 1);
		},
		/** The marks of a workspace, each below the oldest of `waiting` in
		 * its conversation: what still waits is not decided yet. */
		marks(
			organization: OrganizationId,
			waiting: Iterable<{ conversation: ConversationId; seq: number }>,
		): Map<ConversationId, number> {
			const oldest = new Map<ConversationId, number>();
			for (const { conversation, seq } of waiting)
				oldest.set(
					conversation,
					Math.min(oldest.get(conversation) ?? seq, seq),
				);
			return new Map(
				[...(judged.get(organization) ?? [])].map(([conversation, seq]) => [
					conversation,
					Math.min(
						seq,
						(oldest.get(conversation) ?? Number.POSITIVE_INFINITY) - 1,
					),
				]),
			);
		},
	};
}
