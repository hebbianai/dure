// How the new Work screen (#2651) shows a conversation between the person and
// one agent.
import type { PrincipalId, TeamChannelsSnapshot, TeamMessage, TeamPrincipal } from "@/lib/team/teamModel";
import type { Provider } from "@/types";

/** Nobody else is in it to name with @, and it has no threads (#2853). */
const NOT_BETWEEN_TWO: ReadonlySet<string> = new Set(["mention.person", "mention.agent", "thread.reply"]);

/** What the person may do in a conversation of two. */
export function grantedBetweenTwo(granted: readonly string[]): readonly string[] {
	return granted.filter((action) => !NOT_BETWEEN_TWO.has(action));
}

/** Where the "new" line stays: after what was read when the conversation
 * opened, or after what the person wrote since, which they read first. */
export function newAfter(readMark: number, messages: readonly TeamMessage[], viewer: PrincipalId): number {
	let mark = readMark;
	for (const message of messages) if (message.author === viewer && message.seq > mark) mark = message.seq;
	return mark;
}

/** The snapshot with each agent its provider, where the app knows the agent
 * by its id on that backend and the workspace did not say it. */
export function withProviders(
	snapshot: TeamChannelsSnapshot,
	providers: ReadonlyMap<string, Provider>,
): TeamChannelsSnapshot {
	let directory: Map<PrincipalId, TeamPrincipal> | undefined;
	for (const [id, principal] of snapshot.directory) {
		if (principal.kind !== "agent" || principal.provider || principal.agentId === undefined) continue;
		const provider = providers.get(principal.agentId);
		if (!provider) continue;
		directory ??= new Map(snapshot.directory);
		directory.set(id, { ...principal, provider });
	}
	return directory ? { ...snapshot, directory } : snapshot;
}
