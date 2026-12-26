import { useEffect } from "react";
import {
	agentLaunchKey,
	holdAgentLaunchPicks,
} from "@/lib/agents/agentLaunchActions";
import type { Agent } from "@/types";

/** Holds the picks of every surface that offers the Agent's launch settings
 * while its pane replaces the runtime (#4171). */
export function useHoldLaunchPicks(agent: Agent, replacing: boolean): void {
	const key = agentLaunchKey(agent);
	useEffect(
		() => (replacing ? holdAgentLaunchPicks(key) : undefined),
		[key, replacing],
	);
}
