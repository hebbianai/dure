// What this computer judged for team chat alerts (#1631): for each
// workspace, the newest message number of each conversation whose alerts
// were decided, whether they went out or not, and the few messages above
// those marks that alerted already. A catch-up after the app was closed,
// or after a watch gap, alerts only what came past the marks and did not
// alert, so nothing alerts twice on one computer.
//
// It is this app's own bookkeeping, so it lives in its local storage, one
// entry per workspace under the app's channel: a dev build never moves the
// stable app's marks. Lost, cleared or unreadable, a workspace has no marks,
// which is a first run: every conversation is marked at its newest message
// and nothing alerts.
import { clientStorage } from "@/lib/persistence/clientStorage";
import { frontendAppChannel } from "@/lib/platform/appChannel";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

export type AlertMarks = ReadonlyMap<ConversationId, number>;

/** A message by its place in its conversation. */
export interface MessagePlace {
	conversation: ConversationId;
	seq: number;
}

/** What is kept of one workspace. */
export interface KeptAlertMarks {
	marks: AlertMarks;
	/** Messages above their conversation's mark that alerted already. */
	alerted: readonly MessagePlace[];
}

/** The most alerted messages kept above the marks. */
const MAX_ALERTED = 100;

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
	return clientStorage;
}

function placeOf({
	storage = localMarkStorage(),
	channel = frontendAppChannel(),
}: AlertMarkPlace) {
	return { storage, prefix: prefixOf(channel) };
}

const number = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

function parseAlertMarksRaw(kept: string | null | undefined): KeptAlertMarks | undefined {
	if (kept === null || kept === undefined) return undefined;
	try {
		const doc: unknown = JSON.parse(kept);
		if (typeof doc !== "object" || doc === null || Array.isArray(doc))
			return undefined;
		const { marks: rawMarks, alerted: rawAlerted } = doc as Record<
			string,
			unknown
		>;
		if (
			typeof rawMarks !== "object" ||
			rawMarks === null ||
			Array.isArray(rawMarks) ||
			!Array.isArray(rawAlerted)
		)
			return undefined;
		const marks = new Map<ConversationId, number>();
		for (const [conversation, seq] of Object.entries(rawMarks)) {
			if (!number(seq)) return undefined;
			marks.set(conversation, seq);
		}
		const alerted: MessagePlace[] = [];
		for (const each of rawAlerted) {
			if (
				!Array.isArray(each) ||
				each.length !== 2 ||
				typeof each[0] !== "string" ||
				!number(each[1])
			)
				return undefined;
			alerted.push({ conversation: each[0], seq: each[1] });
		}
		return { marks, alerted };
	} catch {
		return undefined;
	}
}

/** A workspace's marks, or nothing when there are none to read: never
 * kept, cleared, or not readable as marks. */
export function readAlertMarks(
	organization: OrganizationId,
	place: AlertMarkPlace = {},
): KeptAlertMarks | undefined {
	const { storage, prefix } = placeOf(place);
	try {
		return parseAlertMarksRaw(storage?.getItem(prefix + organization));
	} catch {
		return undefined;
	}
}

/** Keeps what a workspace's window judged: `marks` for the conversations
 * it lists now, and only those, never lower than a mark kept already; and
 * the messages that `alerted` above them. Alerted messages alone keep
 * nothing where no marks are kept yet: that is still a first run, which
 * alerts nothing. */
export function writeAlertMarks(
	organization: OrganizationId,
	{
		marks,
		alerted = [],
	}: { marks?: AlertMarks; alerted?: readonly MessagePlace[] },
	listed: Iterable<ConversationId>,
	place: AlertMarkPlace = {},
): void {
	const { storage, prefix } = placeOf(place);
	const key = prefix + organization;
	let keptRaw: string | null | undefined;
	try {
		keptRaw = storage?.getItem(key);
	} catch {
		return;
	}
	const kept = parseAlertMarksRaw(keptRaw);
	if (!kept && !marks) return;
	let next: Map<ConversationId, number> = new Map(kept?.marks);
	if (marks) {
		next = new Map();
		for (const conversation of listed) {
			const seq = Math.max(
				kept?.marks.get(conversation) ?? -1,
				marks.get(conversation) ?? -1,
			);
			if (seq >= 0) next.set(conversation, seq);
		}
	}
	const seen = new Set<string>();
	const above = [...(kept?.alerted ?? []), ...alerted].filter((each) => {
		const placeKey = JSON.stringify([each.conversation, each.seq]);
		const mark = next.get(each.conversation);
		if (seen.has(placeKey) || (mark !== undefined && each.seq <= mark)) return false;
		seen.add(placeKey);
		return true;
	});
	const doc = {
		marks: Object.fromEntries(next),
		alerted: above
			.slice(-MAX_ALERTED)
			.map(({ conversation, seq }) => [conversation, seq]),
	};
	const serialized = JSON.stringify(doc);
	if (keptRaw === serialized) return;
	try {
		storage?.setItem(key, serialized);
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
	/** Conversations a catch-up could not read, held where it read from. */
	const held = new Map<OrganizationId, AlertMarks>();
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
			const kept = marks?.get(conversation);
			if (marks && kept !== undefined && kept >= seq)
				marks.set(conversation, seq - 1);
		},
		/** Conversations the latest catch-up could not read, at where it
		 * would have read from: their marks stay there until one reads
		 * them. */
		hold(organization: OrganizationId, unread: AlertMarks) {
			held.set(organization, unread);
		},
		/** The marks of a workspace, each below the oldest of `waiting` in
		 * its conversation, and no higher than where it is held: what still
		 * waits is not decided yet. */
		marks(
			organization: OrganizationId,
			waiting: Iterable<MessagePlace>,
		): Map<ConversationId, number> {
			const below = new Map<ConversationId, number>(held.get(organization));
			for (const { conversation, seq } of waiting)
				below.set(
					conversation,
					Math.min(below.get(conversation) ?? seq - 1, seq - 1),
				);
			return new Map(
				[...(judged.get(organization) ?? [])].map(([conversation, seq]) => [
					conversation,
					Math.min(seq, below.get(conversation) ?? seq),
				]),
			);
		},
	};
}
