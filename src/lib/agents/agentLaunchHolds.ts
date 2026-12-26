// Which Agents take no launch pick now, as this window knows it. A leaf, so a
// pane that only holds picks doesn't load what runs them.
import { create } from "zustand";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { Agent } from "@/types";

/** Two computers can each have an Agent with the same ID. */
export const agentLaunchKey = (agent: Agent): string =>
	JSON.stringify([agentBackendProfileId(agent), agent.id]);

/** The Agents whose pane replaces their runtime in a way only that pane knows
 * of, such as a move to another project: no surface takes a pick meanwhile. */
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
