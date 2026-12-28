/** Work searches each personal workspace through the pairing that listed it.
 * Nothing from a search goes into the inbox or the phone's saved lists. */
import { readHostAnswer, type TeamMark } from "@/lib/team/client/contract";
import type { TeamRecentPlace } from "@/lib/team/client/recentContract";
import { recentAgent, recentKey, type RecentListRow, type RecentSource } from "@/lib/team/recentConversations";
import type { TeamMessage } from "@/lib/team/teamModel";
import type { HubSessions } from "./allSessions";
import { type HeldAccounts, type HostAccount, oneOfEachAccount } from "./hostAccounts";
import { type personalCommands, readPersonal } from "./personalCommands";
import { type Place, placeOf } from "./personalPlaces";
import type { WorkSearch } from "./workList";

interface Match {
	readonly talk: RecentListRow;
	readonly message: TeamMessage;
}

export interface WorkMatches {
	readonly hits: readonly Match[];
	readonly missed: readonly { computer: string; why: "old" | "unreachable" | "failed" | "part" }[];
	readonly pending: boolean;
	readonly more: boolean;
}

type Query = typeof personalCommands.hubPersonalQuery;
type Show = (matches: WorkMatches) => void;
const PAGE = 50;
const MAX_SEARCH_BYTES = 256; // dure_team::host::search
const EMPTY: WorkMatches = { hits: [], missed: [], pending: false, more: false };
const MAX_PAGES = 20; // As on desktop, look through at most 1,000 conversations.

/** Only an authorized recent row from the same place can name and open a
 * hit. Follow its cursor when newer conversations filled the first page. */
async function searchPlace(query: Query, place: Place, text: string, listed: RecentSource | undefined, current: () => boolean): Promise<WorkMatches> {
	// Older hits can predate the list. Their authors can only be marked
	// once we have read the participants of the matching conversation.
	const talks = new Map<string, RecentListRow>();
	const collect = (source: RecentSource, wanted?: Set<string>) => {
		for (const row of source.rows) {
			if (wanted && !wanted.delete(row.conversation)) continue;
			talks.set(row.conversation, { key: recentKey(place.id, row.conversation), source, row });
		}
	};
	if (listed) collect(listed);
	const mark: TeamMark = ({ conversation, author }) =>
		talks.get(conversation)?.row.with.some((party) => party.principal === author) ? "agent" : "local";
	const ask = async (asked: Parameters<Query>[1]) =>
		readPersonal(await query(place.id, asked), ({ answer }) => readHostAnswer(answer, mark));
	const found = await ask({ read: "search", kinds: ["dm"], text, limit: PAGE });
	if ("refused" in found) {
		// A personal workspace is founded only when a conversation is opened.
		if (found.refused.reason === "computer.remote_unsupported") return EMPTY;
		return missed(place, found.refused.reason === "unsupported" ? "old" : "failed");
	}
	if (found.answer !== "found") return missed(place, "failed");
	const wanted = new Set(found.hits.map(({ conversation }) => conversation).filter((id) => !talks.has(id)));
	let after: TeamRecentPlace | undefined;
	for (let page = 0; current() && wanted.size && page < MAX_PAGES; page++) {
		const read = await ask({ read: "recent", kinds: ["dm"], limit: PAGE, ...(after && { after }) });
		if (!("answer" in read) || read.answer !== "recent") break;
		collect({ id: place.id, label: place.label, reachable: true, readAtMs: Date.now(), rows: read.items }, wanted);
		if (!read.next || read.next.conversation === after?.conversation) break;
		after = read.next;
	}
	const hits = found.hits.flatMap((message) => {
		const talk = talks.get(message.conversation);
		if (talk?.row.kind !== "dm" || !recentAgent(talk.row) || talk.row.failedStart || message.deletedAtMs !== undefined) return [];
		return [{ talk, message: talk.source === listed ? message : { ...message, shownAs: mark(message) } }];
	});
	return {
		hits, more: found.more, pending: false,
		missed: found.complete && !wanted.size ? [] : [{ computer: place.label, why: "part" }],
	};
}

function missed(place: Place, why: "old" | "unreachable" | "failed"): WorkMatches {
	return { hits: [], missed: [{ computer: place.label, why }], pending: false, more: false };
}

export function createWorkMessageSearch(query: Query) {
	let places: readonly (Place & { reachable: boolean; supports: boolean; account?: HostAccount | null })[] = [];
	// A listing can outlive a change of account. Only reuse its rows for
	// the pairing and account that first supplied them.
	const owners = new WeakMap<RecentSource["rows"], string>();
	const said = new Map<string, RecentSource>();
	let selected: (RecentListRow & { match: number }) | undefined;
	let identity = "";
	let words = "";
	let computer: string | undefined;
	let show: Show | undefined;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let answers = new Map<string, WorkMatches>();

	function tell() {
		const all = [...answers.values()];
		show?.({
			hits: all.flatMap((answer) => answer.hits).sort((a, b) => b.message.createdAtMs - a.message.createdAtMs),
			missed: all.flatMap((answer) => answer.missed),
			more: all.some((answer) => answer.more),
			pending: all.some((answer) => answer.pending),
		});
	}

	function start() {
		clearTimeout(timer);
		selected = undefined;
		const run = new Map<string, WorkMatches>();
		answers = run;
		const text = words;
		if (!text || new TextEncoder().encode(text).length > MAX_SEARCH_BYTES) return tell();
		const pending = places.filter((place) => {
			if (computer !== undefined && place.label !== computer) return false;
			if (!place.reachable) run.set(place.id, missed(place, "unreachable"));
			else if (!place.supports) run.set(place.id, missed(place, "old"));
			else {
				run.set(place.id, { ...EMPTY, pending: true });
				return true;
			}
			return false;
		});
		tell();
		if (!pending.length) return;
		timer = setTimeout(() => {
			const current = () => answers === run;
			for (const place of pending) {
				void searchPlace(query, place, text, said.get(place.id), current).catch(() => missed(place, "failed")).then((answer) => {
					if (!current()) return;
					run.set(place.id, answer);
					tell();
				});
			}
		}, 250);
	}

	function listed(sources: readonly RecentSource[]) {
		said.clear();
		for (const source of sources) {
			const place = places.find(({ id }) => id === source.id);
			if (!place?.reachable || !source.reachable) continue;
			const owner = JSON.stringify([place.id, place.account]);
			if (!owners.has(source.rows)) owners.set(source.rows, owner);
			if (owners.get(source.rows) === owner) said.set(place.id, source);
		}
	}

	return {
		listed,
		get selected() { return selected; },
		select(talk: RecentListRow & { match?: number }) {
			// The account or query might have changed while this row was pressed.
			if (talk.match !== undefined && !answers.get(talk.source.id)?.hits.some((hit) =>
				hit.talk.row === talk.row && hit.message.seq === talk.match,
			)) return false;
			selected = talk.match === undefined ? undefined : { ...talk, match: talk.match };
			return true;
		},
		observe(paired: readonly Place[], hubs: Readonly<Record<string, HubSessions>>, failed: Readonly<Record<string, string>>, held: HeldAccounts["hubs"], sources: readonly RecentSource[] = []) {
			const targets = paired.map((place) => {
				const hub = hubs[place.hubId];
				const account = place.id === place.hubId ? hub?.account : hub?.boxes?.find((box) => box.box_id === placeOf(place.id).boxId);
				const supports = !!hub?.personal && !!hub.personalSearchV1;
				return {
					...place, supports, account, reachable: !!hub?.reachable && !failed[place.hubId],
					// Among reachable pairings of one account, prefer one that can search.
					readAtMs: supports ? (sources.find(({ id }) => id === place.id)?.readAtMs ?? 0) : -1,
				};
			});
			places = oneOfEachAccount(targets, held).map(({ readAtMs: _, ...target }) => target);
			listed(sources);
			const next = JSON.stringify(places);
			if (next === identity) return;
			identity = next;
			if (words) start();
		},
		look(search: WorkSearch, draw: Show) {
			show = draw;
			const text = search.query.replace(/[\s\p{Cc}]+/gu, " ").trim();
			const label = search.scope?.kind === "computer" ? search.scope.label : undefined;
			if (words === text && computer === label) return tell();
			words = text;
			computer = label;
			start();
		},
		stop() {
			if (!show) return;
			show = undefined;
			words = "";
			start();
		},
	};
}
