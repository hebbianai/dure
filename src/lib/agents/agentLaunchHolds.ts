// Which Agents take no launch pick now, as this window knows it. A leaf, so a
// pane that only holds picks doesn't load what runs them.
import { create } from "zustand";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { Agent } from "@/types";

/** Two computers can each have an Agent with the same ID. */
const launchKey = (backendProfileId: string, agentId: string): string =>
	JSON.stringify([backendProfileId, agentId]);

export const agentLaunchKey = (agent: Agent): string =>
	launchKey(agentBackendProfileId(agent), agent.id);

/** The Agents whose runtime an operation of this window replaces, such as a
 * move to another project: no surface takes a pick meanwhile. */
export const useAgentLaunchHolds = create<Readonly<Record<string, number>>>(
	() => ({}),
);

/** Holds every pick for the Agent, until the returned stop. */
export function holdAgentLaunchPicks(key: string): () => void {
	const add = (count: number) => {
		const { [key]: held = 0, ...others } = useAgentLaunchHolds.getState();
		const next = held + count;
		useAgentLaunchHolds.setState(
			next > 0 ? { ...others, [key]: next } : others,
			true,
		);
	};
	add(1);
	return () => add(-1);
}

/** Runs what replaces the Agent's runtime, with its picks held. */
export async function withLaunchPicksHeld<T>(
	backendProfileId: string,
	agentId: string,
	run: () => Promise<T>,
): Promise<T> {
	const release = holdAgentLaunchPicks(launchKey(backendProfileId, agentId));
	try {
		return await run();
	} finally {
		release();
	}
}
