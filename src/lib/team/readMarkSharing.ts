// What the person read in one window, shown read in every window (#1631):
// each team client store keeps its own read marks and tells the host, and
// the watch does not carry them, so a conversation read in a torn-out window
// would stay unread in the others, the app badge with them. The same holds
// for two stores of one window: what the Work screen reads counts no more on
// the rail, which counts the team space's store (#2970).
import {
	currentWindowLabel,
	hearWindows,
	tellWindows,
} from "@/lib/platform/windowBroadcast";
import type {
	ReadMark,
	TeamClientStore,
} from "@/lib/team/client/teamClientStore";

const READ_MARK_EVENT = "team:read-mark";

const count = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

/** A read mark another window told of, when it reads as one. */
export function readReadMark(value: unknown): ReadMark | undefined {
	if (typeof value !== "object" || value === null) return undefined;
	const { organization, conversation, seq } = value as Record<string, unknown>;
	return typeof organization === "string" &&
		typeof conversation === "string" &&
		count(seq)
		? { organization, conversation, seq }
		: undefined;
}

/** The stores of this window that share what is read in them. */
const sharing = new Set<TeamClientStore>();

/** Also used when the Work list marks a conversation read without opening it. */
export function shareReadMark(mark: ReadMark, source?: TeamClientStore): void {
	for (const other of sharing) if (other !== source) other.heardReadMark(mark);
	tellWindows(READ_MARK_EVENT, mark);
}

/** Tells every other store, in this window and the others, what the person
 * reads in `store`, and shows read in it what they read in another, until
 * the returned stop. */
export function shareReadMarks(store: TeamClientStore): () => void {
	const own = currentWindowLabel();
	sharing.add(store);
	const stopTelling = store.observeReadMarks((mark) => shareReadMark(mark, store));
	const stopHearing = hearWindows(
		READ_MARK_EVENT,
		readReadMark,
		(window, mark) => {
			if (window !== own) store.heardReadMark(mark);
		},
	);
	return () => {
		sharing.delete(store);
		stopTelling();
		stopHearing();
	};
}
