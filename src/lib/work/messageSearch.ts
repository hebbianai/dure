// What a search of the Work list found among the messages (#3270), of every
// backend together. Each is asked by itself, one search at a time, and what it
// found stays until it answers anew: a slow one holds up no other, and
// messages that keep coming never keep an answer from showing.
import { directKey, type DirectSearched, type DirectSource } from "@/lib/team/direct/directConversations";
import type { TeamMessage } from "@/lib/team/teamModel";

export interface MessageSearch {
	/** The words that were searched for. */
	text: string;
	/** Newest first, each with the `key` of its conversation in the list. */
	hits: readonly { key: string; message: TeamMessage }[];
	/** The backends that were not searched, or only in `part`. */
	missed: readonly { source: DirectSource; why: "unreachable" | "old" | "part" }[];
	/** Older messages match too. */
	more: boolean;
	/** A backend has not answered yet. */
	pending: boolean;
}

/** A backend to search, and `at`: how it is and what was said there last.
 * While that stays the same, so does what it finds. */
export interface SearchedSource {
	source: DirectSource;
	at: string;
}

interface Held extends SearchedSource {
	asking: boolean;
	/** Something changed since it was asked. */
	changed: boolean;
	answer?: Exclude<DirectSearched, "reading">;
}

/** Tells what was found each time a backend answers. */
export function createMessageSearch(
	ask: (profile: string, text: string) => Promise<DirectSearched>,
	told: (found: MessageSearch) => void,
) {
	let text = "";
	const held = new Map<string, Held>();

	const tell = () => {
		const all = [...held.values()];
		const hits = all.flatMap(({ source, answer }) =>
			typeof answer === "object"
				? answer.hits.map((message) => ({ key: directKey(source.profile, message.conversation), message }))
				: [],
		);
		told({
			text,
			hits: hits.sort((a, b) => b.message.createdAtMs - a.message.createdAtMs),
			missed: all.flatMap(({ source, answer }) => {
				const why = typeof answer === "object" ? answer.part && "part" : answer;
				return why ? [{ source, why }] : [];
			}),
			more: all.some(({ answer }) => typeof answer === "object" && answer.more),
			pending: all.some(({ answer }) => answer === undefined),
		});
	};
	const run = async (each: Held) => {
		each.asking = true;
		each.changed = false;
		const answer = await ask(each.source.profile, text);
		// Stopped, or other words are searched for by now.
		if (held.get(each.source.profile) !== each) return;
		each.asking = false;
		// In a short break what it found before stays.
		if (answer !== "reading") each.answer = answer;
		tell();
		if (each.changed) void run(each);
	};
	return {
		/** Searches `sources` for `words`: each that was not yet, or where
		 * something changed since. */
		look(words: string, sources: readonly SearchedSource[]) {
			if (words !== text) held.clear();
			text = words;
			const gone = new Set(held.keys());
			let renamed = false;
			for (const { source, at } of sources) {
				gone.delete(source.profile);
				const before = held.get(source.profile);
				renamed ||= before !== undefined && before.source.server !== source.server;
				const same = before?.at === at;
				const each = Object.assign(before ?? { asking: false, changed: false }, { source, at });
				held.set(source.profile, each);
				if (same) continue;
				each.changed = true;
				if (!each.asking) void run(each);
			}
			for (const profile of gone) held.delete(profile);
			if (renamed || gone.size > 0 || held.size === 0) tell();
		},
		stop() {
			held.clear();
		},
	};
}
