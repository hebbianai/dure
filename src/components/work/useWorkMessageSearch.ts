import { useEffect, useRef, useState } from "react";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { directKey, type DirectConversationsState } from "@/lib/team/direct/directConversations";
import { createMessageSearch, type MessageSearch, type SearchedSource } from "@/lib/work/messageSearch";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** How long the person pauses before their words are looked for. */
const PAUSE_MS = 250;

/** What the agents and the person said that holds what they search the Work
 * list for (#3270): while they type on, what was found before stays, and the
 * search is `pending`. Undefined while there is nothing to search for or
 * nothing was found yet. */
export function useWorkMessageSearch({
	rows,
	sources,
}: Pick<DirectConversationsState, "rows" | "sources">): MessageSearch | undefined {
	const query = useWorkConversationStore((state) => state.query) ?? "";
	// One line of words, as a backend takes it: a pasted one may hold tabs.
	const text = query.replace(/[\s\p{Cc}]+/gu, " ").trim();
	const [found, setFound] = useState<MessageSearch>();
	const [search] = useState(() =>
		createMessageSearch((profile, words) => directConversations().search(profile, words), setFound),
	);
	const listed = new Set(rows.map((row) => row.key));
	const looked = sources.map(({ profile, server, state }): SearchedSource => {
		const newest = rows.find((row) => row.source.profile === profile);
		// The list may let go of an old conversation: a search lists it again.
		const unlisted = found?.hits.some(({ key }) => key.startsWith(directKey(profile, "")) && !listed.has(key));
		return {
			source: { profile, ...(server === undefined ? {} : { server }) },
			at: JSON.stringify([state, newest?.conversation, newest?.newest.seq, newest?.newest.text, unlisted ?? false]),
		};
	});
	const latest = useRef(looked);
	latest.current = looked;
	const there = JSON.stringify(looked);
	useEffect(() => {
		void there;
		if (!text) {
			search.stop();
			return setFound(undefined);
		}
		const timer = setTimeout(() => search.look(text, latest.current), PAUSE_MS);
		return () => clearTimeout(timer);
	}, [text, there, search]);
	useEffect(() => () => search.stop(), [search]);
	return text && found ? { ...found, pending: found.pending || found.text !== text } : undefined;
}
