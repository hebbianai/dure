/**
 * What agents said to the person, as this phone knows it (#2824): the
 * conversations of every paired computer that serves them.
 *
 * One watch per computer says when to read again, and the first read comes as
 * the watch is taken. The last answer of each computer is kept on this phone,
 * so a computer that can't be reached still shows what it said, with when that
 * was. "Forget" clears it with the rest (`phoneForget.ts`).
 */

import { readHostAnswer } from "@/lib/team/client/contract";
import type { TeamRecentRow } from "@/lib/team/client/recentAnswer";
import type { RecentSource } from "@/lib/team/recentConversations";
import type { HubSessions } from "./allSessions";
import { createHubWatch, type HubWatch, rewatchDelay } from "./hubWatch";
import { type personalCommands, readPersonal } from "./personalCommands";
import type { watchCommands } from "./watchCommands";

const KEPT_KEY = "dure.phone.personal.v1";
/** How many conversations are asked of one computer, and so kept of it. */
const LISTED = 50;

/** One computer's last answer, as it gave it. */
interface Kept {
	readonly readAtMs: number;
	readonly answer: unknown;
}

interface Entry {
	label: string;
	/** The computer listed its sessions last time, so it can be asked. */
	listed: boolean;
	/** Reads that failed in a row. */
	failures: number;
	kept?: Kept;
	rows: readonly TeamRecentRow[];
	readonly watch: HubWatch;
	reading: boolean;
	/** Something was said while a read was out. */
	again: boolean;
	retry?: ReturnType<typeof setTimeout>;
}

export interface PersonalInbox {
	/** These computers are paired, and this is what those that listed said. */
	observe(
		paired: readonly { readonly id: string; readonly label: string }[],
		listed: Readonly<Record<string, HubSessions>>,
	): void;
	/** What each computer said last (`recentList` makes one list of it). */
	sources(): readonly RecentSource[];
	dispose(): void;
}

function readRows(answer: unknown): readonly TeamRecentRow[] | undefined {
	const read = readHostAnswer(answer, () => "agent");
	return "answer" in read && read.answer === "recent" ? read.items : undefined;
}

function loadKept(storage: Storage): Record<string, Kept> {
	try {
		const kept: unknown = JSON.parse(storage.getItem(KEPT_KEY) ?? "{}");
		return typeof kept === "object" && kept !== null ? (kept as Record<string, Kept>) : {};
	} catch {
		return {};
	}
}

/** @param options.changed is told when `sources()` changed. */
export function createPersonalInbox(options: {
	readonly query: typeof personalCommands.hubPersonalQuery;
	readonly watch: typeof watchCommands.hubPersonalWatch;
	readonly storage: Storage;
	readonly changed: () => void;
	readonly now?: () => number;
}): PersonalInbox {
	const now = options.now ?? Date.now;
	const entries = new Map<string, Entry>();
	const atStart = loadKept(options.storage);

	function keep(): void {
		const kept = [...entries].flatMap(([id, entry]) => (entry.kept ? [[id, entry.kept]] : []));
		try {
			options.storage.setItem(KEPT_KEY, JSON.stringify(Object.fromEntries(kept)));
		} catch {
			// A full or blocked store: the list still shows what was read now.
		}
	}

	function read(id: string, entry: Entry): void {
		if (entry.reading) {
			entry.again = true;
			return;
		}
		clearTimeout(entry.retry);
		entry.reading = true;
		const current = () => entries.get(id) === entry;
		const landed = (answer: unknown) => {
			if (!current()) return;
			const rows = readRows(answer);
			entry.reading = false;
			entry.failures = rows ? 0 : entry.failures + 1;
			if (rows) {
				entry.kept = { readAtMs: now(), answer };
				entry.rows = rows;
				keep();
			}
			options.changed();
			if (entry.again) {
				entry.again = false;
				read(id, entry);
			} else if (!rows && entry.listed) {
				entry.retry = setTimeout(() => read(id, entry), rewatchDelay(entry.failures));
			}
		};
		options.query(id, { read: "recent", kinds: ["dm"], limit: LISTED }).then(
			(outcome) => landed(readPersonal<unknown>(outcome, (document) => document.answer)),
			() => landed(undefined),
		);
	}

	function enter(id: string, label: string): Entry {
		const kept = atStart[id];
		const rows = kept && Number.isSafeInteger(kept.readAtMs) ? readRows(kept.answer) : undefined;
		const entry: Entry = {
			label,
			listed: false,
			failures: 0,
			...(rows ? { kept } : {}),
			rows: rows ?? [],
			watch: createHubWatch({
				open: (onNotice) => options.watch(id, onNotice),
				changed: () => read(id, entry),
			}),
			reading: false,
			again: false,
		};
		entries.set(id, entry);
		return entry;
	}

	function leave(id: string, entry: Entry): void {
		entries.delete(id);
		entry.watch.hold(undefined);
		clearTimeout(entry.retry);
	}

	return {
		observe(paired, listed) {
			const serving = new Set<string>();
			for (const { id, label } of paired) {
				const hub = listed[id];
				// Not heard from since the start: what is kept of it still shows.
				if (hub ? !hub.personal : !entries.has(id) && !atStart[id]) continue;
				serving.add(id);
				const entry = entries.get(id) ?? enter(id, label);
				entry.label = label;
				entry.listed = hub?.reachable === true;
				entry.watch.hold(entry.listed ? id : undefined);
				if (!entry.listed) clearTimeout(entry.retry);
			}
			const gone = [...entries].filter(([id]) => !serving.has(id));
			for (const [id, entry] of gone) leave(id, entry);
			if (gone.length) keep();
		},
		sources: () =>
			[...entries].flatMap(([id, entry]) =>
				entry.kept
					? [
							{
								id,
								label: entry.label,
								reachable: entry.listed && entry.failures === 0,
								readAtMs: entry.kept.readAtMs,
								rows: entry.rows,
							},
						]
					: [],
			),
		dispose() {
			for (const [id, entry] of [...entries]) leave(id, entry);
		},
	};
}
