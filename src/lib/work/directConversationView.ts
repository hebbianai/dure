// How the new Work screen (#2651) shows a conversation between the person and
// one agent.
import { handles } from "@/lib/team/client/personalTeamClient";
import type { PrincipalId, TeamChannelsSnapshot, TeamParty, TeamPrincipal } from "@/lib/team/teamModel";
import { workAgentName } from "@/lib/work/conversationList";
import type { Provider } from "@/types";

/** Nobody else is in it to name with @, and it has no threads (#2853). */
const NOT_BETWEEN_TWO: ReadonlySet<string> = new Set(["mention.person", "mention.agent", "thread.reply"]);

/** What the person may do in a conversation of two. */
export function grantedBetweenTwo(granted: readonly string[]): readonly string[] {
	return granted.filter((action) => !NOT_BETWEEN_TWO.has(action));
}

/** The snapshot of a backend: whether it keeps which message a message
 * answers, and the person's name for its server when it runs on one. */
export function withBackend(
	snapshot: TeamChannelsSnapshot,
	{ answers, server }: { answers: boolean; server?: string },
): TeamChannelsSnapshot {
	if (!answers && server === undefined) return snapshot;
	return {
		...snapshot,
		organizations: snapshot.organizations.map((each) => ({
			...each,
			...(answers ? { answers: true as const } : {}),
			...(server === undefined ? {} : { server }),
		})),
	};
}

/** The list can learn a name or a rename after the workspace read its
 * people. Project it onto the same principal on this backend, keeping
 * the workspace's handle and other details. */
export function withParties(snapshot: TeamChannelsSnapshot, parties: readonly TeamParty[]): TeamChannelsSnapshot {
	let directory: Map<PrincipalId, TeamPrincipal> | undefined;
	for (const party of parties) {
		const { kind, principal, agentId } = party;
		if (kind !== "agent" || principal === snapshot.viewer) continue;
		const held = (directory ?? snapshot.directory).get(principal);
		if (held && (held.kind !== "agent" || held.owner !== snapshot.viewer)) continue;
		if (held?.agentId && agentId && held.agentId !== agentId) continue;
		const id = held?.agentId || agentId;
		const name = workAgentName(party) || held?.name;
		const provider = held?.provider ?? party.provider;
		if (!name || (held?.name === name && held.agentId === id && held.provider === provider)) continue;
		directory ??= new Map(snapshot.directory);
		if (held) {
			directory.set(principal, { ...held, name, ...(id && { agentId: id }), ...(provider && { provider }) });
			continue;
		}
		directory.set(principal, {
			kind: "agent",
			id: principal,
			name,
			handle: handles([name])[0],
			owner: snapshot.viewer,
			...(id && { agentId: id }),
			...(provider && { provider }),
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
		const name = workAgentName(principal, app?.title);
		const provider = principal.provider ?? app?.provider;
		if (principal.name === name && principal.provider === provider) continue;
		directory ??= new Map(snapshot.directory);
		directory.set(id, { ...principal, name, provider });
	}
	return directory ? { ...snapshot, directory } : snapshot;
}
