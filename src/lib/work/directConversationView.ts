// How the new Work screen (#2651) shows a conversation between the person and
// one agent.
import { handles } from "@/lib/team/client/personalTeamClient";
import type { PrincipalId, TeamChannelsSnapshot, TeamParty, TeamPrincipal } from "@/lib/team/teamModel";
import type { Provider } from "@/types";

/** Nobody else is in it to name with @, and it has no threads (#2853). */
const NOT_BETWEEN_TWO: ReadonlySet<string> = new Set(["mention.person", "mention.agent", "thread.reply"]);

/** What the person may do in a conversation of two. */
export function grantedBetweenTwo(granted: readonly string[]): readonly string[] {
	return granted.filter((action) => !NOT_BETWEEN_TWO.has(action));
}

/** The snapshot of a backend that keeps which message a message answers. */
export function withAnswers(snapshot: TeamChannelsSnapshot, answers: boolean): TeamChannelsSnapshot {
	if (!answers) return snapshot;
	return { ...snapshot, organizations: snapshot.organizations.map((each) => ({ ...each, answers: true })) };
}

/** The snapshot with every agent `parties` name that its people don't hold,
 * by the name its conversation gives it. The people are read when the
 * workspace opens and when who is in changes; a conversation that began
 * since is with an agent they don't list, and what it wrote would never be
 * named. `parties` are those of the backend's conversations. */
export function withParties(snapshot: TeamChannelsSnapshot, parties: readonly TeamParty[]): TeamChannelsSnapshot {
	let directory: Map<PrincipalId, TeamPrincipal> | undefined;
	for (const { kind, principal, agentId, name = agentId } of parties) {
		if (kind !== "agent" || name === undefined || (directory ?? snapshot.directory).has(principal)) continue;
		directory ??= new Map(snapshot.directory);
		directory.set(principal, {
			kind: "agent",
			id: principal,
			name,
			handle: handles([name])[0],
			owner: snapshot.viewer,
			...(agentId === undefined ? {} : { agentId }),
		});
	}
	return directory ? { ...snapshot, directory } : snapshot;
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
