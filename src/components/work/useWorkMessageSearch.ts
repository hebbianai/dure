import { useEffect, useRef, useState } from "react";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState, MessageSearch } from "@/lib/team/direct/directConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** How long the person pauses before their words are looked for. */
const PAUSE_MS = 250;

/** What the agents and the person said that holds what they search the Work
 * list for (#3270), with the words it was found by: while they type on, what
 * was found before stays, and the search is `pending`. Undefined while there
 * is nothing to search for or nothing was found yet. */
export function useWorkMessageSearch({
	rows,
	sources,
}: Pick<DirectConversationsState, "rows" | "sources">): (MessageSearch & { text: string }) | undefined {
	const query = useWorkConversationStore((state) => state.query) ?? "";
	// One line of words, as a backend takes it: a pasted one may hold tabs.
	const text = query.replace(/[\s\p{Cc}]+/gu, " ").trim();
	const [found, setFound] = useState<MessageSearch & { text: string }>();
	const shown = useRef(found);
	shown.current = found;
	// Searched again once a backend comes or goes, or its newest message is
	// another one or says something else.
	const there = sources
		.map(({ profile, state }) => {
			const newest = rows.find((row) => row.source.profile === profile);
			return JSON.stringify([profile, state, newest?.conversation, newest?.newest.seq, newest?.newest.text]);
		})
		.join("\n");
	useEffect(() => {
		void there;
		if (!text) return setFound(undefined);
		// The same words again: what is on screen stays until all answered.
		const again = shown.current?.text === text;
		let stop = () => {};
		const timer = setTimeout(() => {
			stop = directConversations().search(text, (now) => {
				if (!again || !now.pending) setFound({ ...now, text });
			});
		}, PAUSE_MS);
		return () => {
			clearTimeout(timer);
			stop();
		};
	}, [text, there]);
	return text && found ? { ...found, pending: found.pending || found.text !== text } : undefined;
}
