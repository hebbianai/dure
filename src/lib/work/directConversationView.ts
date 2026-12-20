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

/** What the app knows of one of its agents on a backend. */
export interface AppAgent {
	provider: Provider;
	/** The app's title for it (agentTitle). */
	title: string;
}

/** The snapshot with each agent the app knows by its id on that backend
 * under the app's title, and with its provider where the workspace did not
 * say it. An agent the app doesn't list keeps the backend's name. */
export function withAppAgents(
	snapshot: TeamChannelsSnapshot,
	agents: ReadonlyMap<string, AppAgent>,
): TeamChannelsSnapshot {
	let directory: Map<PrincipalId, TeamPrincipal> | undefined;
	for (const [id, principal] of snapshot.directory) {
		if (principal.kind !== "agent" || principal.agentId === undefined) continue;
		const app = agents.get(principal.agentId);
		if (!app) continue;
		const provider = principal.provider ?? app.provider;
		if (principal.name === app.title && principal.provider === provider) continue;
		directory ??= new Map(snapshot.directory);
		directory.set(id, { ...principal, name: app.title, provider });
	}
	return directory ? { ...snapshot, directory } : snapshot;
}
