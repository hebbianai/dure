import { useEffect, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { LINE_STAYS_MS, lineGoes, lineGone, lineNow, newestOwn, openedLine } from "@/lib/team/readingLine";
import type { TeamListedConversation } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";

/** Where the "New" line of an open conversation stands, and its reading:
 * while the person sees its end (`seen`, as `useTellChatView` says) it is
 * read up to its newest message, and what comes then is not new (#2970). */
export function useReadingMark(listed: TeamListedConversation, seen: boolean): number {
	const { snapshot, actions } = useTeamChannels();
	const { key } = listed;
	const { lastSeq } = listed.conversation;
	const own = newestOwn(snapshot.messages.get(key) ?? [], snapshot.viewer);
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
		if (seen && lastSeq > listed.lastReadSeq) void settle(() => actions.markRead(key, lastSeq));
	}, [actions, key, lastSeq, listed.lastReadSeq, seen]);
	return now.after;
}
