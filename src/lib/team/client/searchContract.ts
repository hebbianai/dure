// The search of what was said (the core's `search` read), read at the boundary.
import { type Document, each, record } from "@/lib/team/client/wireReaders";
import type { TeamMessage } from "@/lib/team/teamModel";

/** The newest messages that hold every word of `text`, in whatever
 * conversations the asker may read. A host offers it with `search.v1`. */
export interface TeamSearch {
	read: "search";
	text: string;
	limit: number;
}

/** What a search found, newest first; `more` when older ones match too, or
 * may. */
interface TeamFound {
	hits: readonly TeamMessage[];
	more: boolean;
}

export function readFound(body: Document, readOne: (item: unknown) => TeamMessage | undefined): TeamFound {
	return { hits: each(body.hits, readOne), more: record(body.next) !== undefined || body.complete !== true };
}
