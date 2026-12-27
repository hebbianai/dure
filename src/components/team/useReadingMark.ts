import { useEffect, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { LINE_STAYS_MS, lineGoes, lineGone, lineNow, newestOwn, openedLine } from "@/lib/team/readingLine";
import type { ChatView } from "@/lib/team/chatViews";
import type { TeamListedConversation } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";

/** Where the "New" line of an open conversation stands, and its reading, by
 * what the person sees of it now (`told`, as `useTellChatView` gives it back,
 * the rule alerts follow). While they see its end, or the end of the thread
 * open beside it, it is read up to its newest message; what comes while they
 * see its end is not new (#2970). */
export function useReadingMark(listed: TeamListedConversation, told: ChatView | null): number {
	const { snapshot, actions } = useTeamChannels();
	const { key } = listed;
	const { lastSeq } = listed.conversation;
	const messages = snapshot.messages.get(key);
	// Nothing is on screen until its messages are read.
	const seen = told?.latest === true && messages !== undefined;
	const read = seen || told?.thread?.latest === true;
	const own = newestOwn(messages ?? [], snapshot.viewer);
	const [line, setLine] = useState(() => openedLine(listed.lastReadSeq));
	// Moved as it renders, so no frame shows the line over what came in view.
	const now = lineNow(line, lastSeq, own, seen);
	if (now !== line) setLine(now);
	const goes = lineGoes(now);
	useEffect(() => {
		if (!goes) return;
		const timer = setTimeout(() => setLine(lineGone), LINE_STAYS_MS);
		return () => clearTimeout(timer);
	}, [goes]);
	useEffect(() => {
		// Reading is best effort: a refused mark only leaves the count.
		if (read && lastSeq > listed.lastReadSeq) void settle(() => actions.markRead(key, lastSeq));
	}, [actions, key, lastSeq, listed.lastReadSeq, read]);
	return now.after;
}
