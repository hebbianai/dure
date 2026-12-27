/**
 * What agents said to the person, as this phone knows it (#2824): the
 * conversations of every place that keeps some (`personalPlaces.ts`), a paired
 * computer or a server it asks.
 *
 * One watch per computer says when to read again, and the first read comes as
 * the watch is taken. The last answer of each computer is kept on this phone,
 * so a computer that can't be reached still shows what it said, with when that
 * was. "Forget" clears it with the rest (`phoneForget.ts`).
 */

import { record } from "@/lib/team/client/wireReaders";
import { readHostAnswer } from "@/lib/team/client/contract";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { firstMessageTime, type RecentSource } from "@/lib/team/recentConversations";
import type { HubSessions } from "./allSessions";
import { createHubWatch, type HubWatch, rewatchDelay } from "./hubWatch";
import { type personalCommands, readPersonal } from "./personalCommands";
import { type Kept, keepLists, keptLists } from "./personalKept";
import { isServer, type Place, placeOf } from "./personalPlaces";
import type { watchCommands } from "./watchCommands";

/** How many conversations are asked of one computer, and so kept of it. */
const LISTED = 50;

/** How long a place that keeps no messages is left before it is asked again,
 *  and how long a server that isn't watched goes unread: its agents' first or
 *  newest message shows within this, once the list lands. A phone from before
 *  servers asks a computer that keeps none of its own as often. */
const ASKED_AGAIN_MS = 60_000;

/** How many servers of one computer are watched at once, those with the newest
 *  messages: a phone holds at most eight connections to a computer, and its
 *  reads and chats need some. Any other is read again when the list lands, at
 *  most every `ASKED_AGAIN_MS`. */
const WATCHED_SERVERS = 3;

/** A computer's servers are read one at a time, each read on its own
 *  connection, the one asked longest ago first. */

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
	/** When it said, or was last asked whether, it still has nothing to show:
	 *  it shows nowhere, and is neither watched nor asked again until a while
	 *  has passed. What was kept of it stays, as it may have said so only
	 *  because the app had not yet learned its servers. */
	none?: number;
	kept?: Kept;
	rows: readonly TeamRecentConversation[];
	readonly watch: HubWatch;
	reading: boolean;
	/** When it was last read, or a read of it started. */
	askedAt?: number;
	/** Something was said while a read was out. */
	again: boolean;
	/** A read waits for another server of its computer (`read`). */
	queued?: boolean;
	retry?: ReturnType<typeof setTimeout>;
	/** Told once the read under way, and one asked for meanwhile, landed. */
	landed?: () => void;
}

/** Whether a place answers, and when what is kept of it was read, if ever. */
export interface PlaceReach {
	readonly id: string;
	readonly label: string;
	readonly reachable: boolean;
	readonly readAtMs?: number;
}

export interface PersonalInbox {
	/** These are the places of the paired computers. Those computers that
	 * listed said this, and these could not be read, with why. */
	observe(
		places: readonly Place[],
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
	/** Each place it asks, also one never read, and not one set aside as
	 *  having nothing: the computers sheet's (#2824). */
	reach(): readonly PlaceReach[];
	dispose(): void;
}

/** The failure belongs to the live answer only, never to the saved list. */
function keptAnswer(answer: unknown): unknown {
	const doc = record(answer);
	const page = record(doc?.with);
	if (!page || !Array.isArray(page.items)) return answer;
	const items = page.items.map((item: unknown) => {
		const row = record(item);
		if (!row || !("failedStart" in row)) return item;
		const { failedStart: _start, ...rest } = row;
		return rest;
	});
	return { ...doc, with: { ...page, items } };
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
	/** The paired computers, by the places they were given in. */
	let pairedNow: ReadonlySet<string> = new Set();
	/** Those places, listed or not yet: an answer put back from an alert may wait
	 *  under one this phone holds no list of. */
	let placesNow: ReadonlySet<string> = new Set();
	/** The servers watched now (`WATCHED_SERVERS`). */
	let watchedNow: ReadonlySet<string> = new Set();
	const watched = (id: string) => !isServer(id) || watchedNow.has(id);

	/** Keeps what was read of each place. One its computer no longer lists, as a
	 * server only the closed app knows, waits with what was typed to it until
	 * it is listed again, while its computer is paired. */
	function keep(): void {
		const kept = new Map(
			[...entries].flatMap(([id, entry]): [string, Kept][] => (entry.kept ? [[id, entry.kept]] : [])),
		);
		for (const [id, list] of keptLists(options.storage))
			if (!entries.has(id) && pairedNow.has(placeOf(id).hubId)) kept.set(id, list);
		keepLists(options.storage, kept, new Set([...placesNow, ...kept.keys()]));
	}

	/** The servers of this computer, with their entries. */
	const serversOf = (hubId: string) =>
		[...entries].filter(([id]) => isServer(id) && placeOf(id).hubId === hubId);

	/** Starts the next server read of a computer, once none of its is out: a
	 *  watched or open server's, which follows what was said there, before the
	 *  others, and among them the one that waited longest. */
	function next(hubId: string): void {
		const servers = serversOf(hubId);
		if (servers.some(([, entry]) => entry.reading)) return;
		const later = (id: string) => Number(!watched(id) && shown !== id);
		const [first] = servers
			.filter(([, entry]) => entry.queued)
			.sort(([a, one], [b, other]) => later(a) - later(b) || (one.askedAt ?? 0) - (other.askedAt ?? 0));
		if (first) read(...first);
	}

	function read(id: string, entry: Entry): void {
		if (entry.reading) {
			entry.again = true;
			return;
		}
		const server = isServer(id) ? placeOf(id).hubId : undefined;
		entry.queued = server !== undefined && serversOf(server).some(([, other]) => other.reading);
		if (entry.queued) return;
		clearTimeout(entry.retry);
		entry.reading = true;
		entry.askedAt = now();
		const current = () => entries.get(id) === entry;
		const landed = (answer: unknown, none = false) => {
			settle(answer, none);
			if (server !== undefined) next(server);
		};
		const settle = (answer: unknown, none: boolean) => {
			if (!current()) return;
			entry.reading = false;
			const rows = none ? undefined : readRows(answer);
			const aside = entry.none !== undefined;
			if (none || (aside && !rows)) {
				// Keep a read requested after open, but discard notices from the old watch.
				const refresh = entry.again && entry.landed;
				entry.again = false;
				if (none) setAside(id, entry);
				if (refresh) read(id, entry);
				else entry.landed?.();
				return;
			}
			entry.none = undefined;
			if (aside) hold(id, entry);
			entry.failures = rows ? 0 : entry.failures + 1;
			entry.away = !rows;
			if (rows) {
				const readAtMs = now();
				entry.kept = { readAtMs, answer: keptAnswer(answer) };
				entry.rows = rows.map((row) => {
					if (row.failedStart === null) {
						const prior = entry.rows.find((before) => before.conversation === row.conversation);
						row = { ...row, failedStart: prior?.failedStart };
					}
					return firstMessageTime(entry.rows, row, readAtMs);
				});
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
			(outcome) =>
				landed(
					readPersonal<unknown>(outcome, (document) => document.answer),
					"failed" in outcome && outcome.failed === "remote_unsupported",
				),
			() => landed(undefined),
		);
	}

	/** It has nothing to show (`Entry.none`). */
	function setAside(id: string, entry: Entry): void {
		entry.none = now();
		entry.failures = 0;
		entry.away = false;
		hold(id, entry);
		options.changed(id);
	}

	function enter(id: string, label: string): Entry {
		const kept = atStart.get(id) ?? keptLists(options.storage).get(id);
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
					if (entry.none === undefined && (!entry.away || entry.heard === "listed")) read(id, entry);
				},
			}),
			reading: false,
			again: false,
		};
		entries.set(id, entry);
		return entry;
	}

	/** Watches a place that can be asked, and the one a conversation is open of. */
	function hold(id: string, entry: Entry): void {
		const asked = entry.none === undefined && (shown === id || (entry.heard === "listed" && watched(id)));
		entry.watch.hold(asked ? id : undefined);
	}

	/** The servers of each computer with the newest messages, as many as are
	 *  watched; one that can't be reached comes after those that answer. */
	function newestServers(): ReadonlySet<string> {
		const newest = (entry: Entry) => Math.max(0, ...entry.rows.map((row) => row.newest.atMs));
		const servers = [...entries]
			.filter(([id, entry]) => isServer(id) && entry.none === undefined)
			.sort(([, a], [, b]) => Number(a.away) - Number(b.away) || newest(b) - newest(a));
		const taken = new Map<string, number>();
		return new Set(
			servers.flatMap(([id]) => {
				const { hubId } = placeOf(id);
				const count = taken.get(hubId) ?? 0;
				taken.set(hubId, count + 1);
				return count < WATCHED_SERVERS ? [id] : [];
			}),
		);
	}

	/** What a computer says of a place; `observe` holds its watch after. */
	function hear(id: string, entry: Entry, heard: Heard): void {
		if (entry.heard === heard) return;
		entry.heard = heard;
		// It answers again: watch now, and not after the wait that grew meanwhile;
		// one not watched is read now too, not up to a minute later.
		if (heard === "listed") {
			entry.watch.hold(undefined);
			entry.askedAt = undefined;
		}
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
		observe(places, listed, failed) {
			const pairedBefore = pairedNow;
			pairedNow = new Set(places.map(({ hubId }) => hubId));
			placesNow = new Set(places.map(({ id }) => id));
			const serving = new Set<string>();
			for (const { id, hubId, label } of places) {
				const hub = listed[hubId];
				if (hub && !hub.personal) {
					atStart.delete(id);
					continue;
				}
				// Not heard from since the start: what is kept of it still shows.
				if (!hub && !entries.has(id) && !atStart.has(id)) continue;
				serving.add(id);
				const entry = entries.get(id) ?? enter(id, label);
				entry.label = label;
				if (entry.none !== undefined && now() - entry.none >= ASKED_AGAIN_MS) {
					entry.none = now();
					read(id, entry);
				}
				const lost = hub ? !hub.reachable : Boolean(failed[hubId]);
				hear(id, entry, lost ? "lost" : hub ? "listed" : "nothing");
			}
			const gone = [...entries].filter(([id]) => !serving.has(id));
			for (const [id, entry] of gone) leave(id, entry);
			watchedNow = newestServers();
			for (const [id, entry] of entries) {
				hold(id, entry);
				const due = now() - (entry.askedAt ?? Number.NEGATIVE_INFINITY) >= ASKED_AGAIN_MS;
				if (!watched(id) && shown !== id && entry.none === undefined && entry.heard === "listed" && due)
					read(id, entry);
			}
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
				entry.kept && entry.none === undefined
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
		reach: () =>
			[...entries].flatMap(([id, entry]) =>
				entry.none === undefined
					? [{ id, label: entry.label, reachable: !entry.away, ...(entry.kept ? { readAtMs: entry.kept.readAtMs } : {}) }]
					: [],
			),
		dispose() {
			for (const [id, entry] of [...entries]) leave(id, entry);
		},
	};
}
