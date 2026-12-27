// The search of what was said (the core's `search` read), read at the boundary.
import { type Document, each, record } from "@/lib/team/client/wireReaders";
import type { TeamConversation, TeamMessage } from "@/lib/team/teamModel";

/** The newest messages that hold every word of `text`, in the conversations
 * of `kinds` the asker may read. A host offers it with `search.v1`. */
export interface TeamSearch {
	read: "search";
	text: string;
	kinds: readonly TeamConversation["kind"][];
	limit: number;
}

/** What a search found, newest first. */
interface TeamFound {
	hits: readonly TeamMessage[];
	/** Older ones match too, or may. */
	more: boolean;
	/** Every such conversation was searched: a host stops at so many. */
	complete: boolean;
}

export function readFound(body: Document, readOne: (item: unknown) => TeamMessage | undefined): TeamFound {
	return {
		hits: each(body.hits, readOne),
		more: record(body.next) !== undefined,
		complete: body.complete === true,
	};
}
