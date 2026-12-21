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
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { RecentSource } from "@/lib/team/recentConversations";
import type { HubSessions } from "./allSessions";
import { createHubWatch, type HubWatch, rewatchDelay } from "./hubWatch";
import { type personalCommands, readPersonal } from "./personalCommands";
import { type Kept, keepLists, keptLists } from "./personalKept";
import type { watchCommands } from "./watchCommands";

/** How many conversations are asked of one computer, and so kept of it. */
const LISTED = 50;

/** What the census last heard of a computer: its listing, that it can't be
 * reached, or nothing yet. */
type Heard = "nothing" | "listed" | "lost";

interface Entry {
	label: string;
	heard: Heard;
	/** It couldn't be reached last time, so what is kept of it may be old. */
	away: boolean;
	/** Reads that failed in a row. */
	failures: number;
	kept?: Kept;
	rows: readonly TeamRecentConversation[];
	readonly watch: HubWatch;
	reading: boolean;
	/** Something was said while a read was out. */
	again: boolean;
	retry?: ReturnType<typeof setTimeout>;
	/** Told once the read under way, and one asked for meanwhile, landed. */
	landed?: () => void;
}

export interface PersonalInbox {
	/** These computers are paired. Those that listed said this, and these
	 * could not be read, with why. */
	observe(
		paired: readonly { readonly id: string; readonly label: string }[],
		listed: Readonly<Record<string, HubSessions>>,
		failed: Readonly<Record<string, string>>,
	): void;
	/** A conversation of this computer is open, or none. It is watched until it
	 * comes back, though the census rests while another screen covers home. */
	show(hubId: string | undefined): void;
	/** Reads a computer's list once more, and resolves as that landed. */
	read(hubId: string): Promise<void>;
	/** What each computer said last (`recentList` makes one list of it). */
	sources(): readonly RecentSource[];
	dispose(): void;
}

function readRows(answer: unknown): readonly TeamRecentConversation[] | undefined {
	const read = readHostAnswer(answer, () => "agent");
	return "answer" in read && read.answer === "recent" ? read.items : undefined;
}

/** @param options.changed is told that what `sources()` says of a computer
 * changed: what its agents said, or that it can't be reached. */
export function createPersonalInbox(options: {
	readonly query: typeof personalCommands.hubPersonalQuery;
	readonly watch: typeof watchCommands.hubPersonalWatch;
	readonly storage: Storage;
	readonly changed: (hubId: string) => void;
	readonly now?: () => number;
}): PersonalInbox {
	const now = options.now ?? Date.now;
	const entries = new Map<string, Entry>();
	/** What was kept when the app started, of computers not seen since. */
	const atStart = new Map(keptLists(options.storage));
	let shown: string | undefined;
	let pairedNow: ReadonlySet<string> = new Set();

	function keep(): void {
		const kept = [...entries].flatMap(([id, entry]): [string, Kept][] => (entry.kept ? [[id, entry.kept]] : []));
		keepLists(options.storage, new Map(kept), pairedNow);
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
			entry.away = !rows;
			if (rows) {
				entry.kept = { readAtMs: now(), answer };
				entry.rows = rows;
				keep();
			}
			options.changed(id);
			if (entry.again) {
				entry.again = false;
				read(id, entry);
				return;
			}
			entry.landed?.();
			// Without a watch the next one taken reads again.
			if (!rows && entry.watch.watched())
				entry.retry = setTimeout(() => read(id, entry), rewatchDelay(entry.failures));
		};
		options.query(id, { read: "recent", kinds: ["dm"], limit: LISTED }).then(
			(outcome) => landed(readPersonal<unknown>(outcome, (document) => document.answer)),
			() => landed(undefined),
		);
	}

	function enter(id: string, label: string): Entry {
		const kept = atStart.get(id);
		atStart.delete(id);
		const rows = kept && readRows(kept.answer);
		const entry: Entry = {
			label,
			heard: "nothing",
			away: false,
			failures: 0,
			...(rows ? { kept } : {}),
			rows: rows ?? [],
			watch: createHubWatch({
				open: (onNotice) => options.watch(id, onNotice),
				changed: () => read(id, entry),
				// A read tells a watch that only ended from a computer that went away,
				// and finds one that answers, though it takes no watch yet.
				ended: () => {
					if (!entry.away || entry.heard === "listed") read(id, entry);
				},
			}),
			reading: false,
			again: false,
		};
		entries.set(id, entry);
		return entry;
	}

	/** Watches a computer that can be asked, and the one a conversation is open of. */
	function hold(id: string, entry: Entry): void {
		entry.watch.hold(entry.heard === "listed" || shown === id ? id : undefined);
	}

	function hear(id: string, entry: Entry, heard: Heard): void {
		if (entry.heard === heard) return;
		entry.heard = heard;
		// It answers again: watch now, and not after the wait that grew meanwhile.
		if (heard === "listed") entry.watch.hold(undefined);
		hold(id, entry);
		if (heard !== "lost" || entry.away) return;
		entry.away = true;
		// Not within the caller's own update.
		queueMicrotask(() => {
			if (entries.get(id) === entry) options.changed(id);
		});
	}

	function leave(id: string, entry: Entry): void {
		entries.delete(id);
		entry.watch.hold(undefined);
		clearTimeout(entry.retry);
		entry.landed?.();
	}

	return {
		observe(paired, listed, failed) {
			const pairedBefore = pairedNow;
			pairedNow = new Set(paired.map(({ id }) => id));
			const serving = new Set<string>();
			for (const { id, label } of paired) {
				const hub = listed[id];
				if (hub && !hub.personal) {
					atStart.delete(id);
					continue;
				}
				// Not heard from since the start: what is kept of it still shows.
				if (!hub && !entries.has(id) && !atStart.has(id)) continue;
				serving.add(id);
				const entry = entries.get(id) ?? enter(id, label);
				entry.label = label;
				const lost = hub ? !hub.reachable : Boolean(failed[id]);
				hear(id, entry, lost ? "lost" : hub ? "listed" : "nothing");
			}
			const gone = [...entries].filter(([id]) => !serving.has(id));
			for (const [id, entry] of gone) leave(id, entry);
			if (gone.length || [...pairedBefore].some((id) => !pairedNow.has(id))) keep();
		},
		show(hubId) {
			const before = shown;
			shown = hubId;
			for (const id of [before, hubId]) {
				const entry = id === undefined ? undefined : entries.get(id);
				if (id !== undefined && entry) hold(id, entry);
			}
		},
		read: async (hubId) => {
			const entry = entries.get(hubId);
			if (!entry) return;
			const landed = new Promise<void>((resolve) => {
				const others = entry.landed;
				entry.landed = () => {
					entry.landed = undefined;
					others?.();
					resolve();
				};
			});
			read(hubId, entry);
			await landed;
		},
		sources: () =>
			[...entries].flatMap(([id, entry]) =>
				entry.kept
					? [
							{
								id,
								label: entry.label,
								reachable: !entry.away,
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
