import type { HmuxSessionSummary } from "@/lib/ipc";
import {
	browserLocalStorage,
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";
import type { Agent } from "@/types";

const STORAGE_KEY = "agent-ide-earlier-host-losses";

/** Sessions whose Host was already gone the first time this app restored
 * Agents by itself. Nothing says whether such a Host went in the last restart
 * or weeks ago, so the caller starts one only where a person looks at it. From
 * then on each loss is seen as it happens and needs no record: the list only
 * shrinks, as Agents move to a new session, go away or prove alive. Without
 * storage every loss counts as an earlier one. */
export function earlierHostLosses(
	agents: readonly Agent[],
	sessions: readonly HmuxSessionSummary[],
): ReadonlySet<string> {
	const storage = browserLocalStorage();
	const stored = readPresentationItem(storage, STORAGE_KEY);
	const alive = new Set(
		sessions
			.filter((session) => session.lifecycle === "ready")
			.map((session) => session.sessionId),
	);
	const down = agents
		.filter(
			({ runtimeBinding }) =>
				runtimeBinding?.runtime === "hmux_managed_v1" &&
				runtimeBinding.source === "local",
		)
		.map((agent) => agent.sessionId)
		.filter((sessionId) => !alive.has(sessionId));
	const known = stored === null ? undefined : new Set(stored.split("\n"));
	const losses = known ? down.filter((id) => known.has(id)) : down;
	const next = losses.join("\n");
	if (storage && next !== stored) {
		writePresentationItem(storage, STORAGE_KEY, next);
	}
	return new Set(losses);
}
