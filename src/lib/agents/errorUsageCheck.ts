import { agentLocation } from "@/lib/agents/agentHostReferences";
import { antigravityUsageCheckAfterError } from "@/lib/ipc";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent, Project } from "@/types";

/** Antigravity reports a usage limit as an error with no reason, which only
 * the account's usage tells apart (#1925). Asks for a check at the first look
 * at each such error, so its limit shows at once and not at the next
 * scheduled check. Another machine's backend checks its own accounts. */
export function createErrorUsageCheck() {
	const seen = new Map<string, string>();
	return (
		agents: readonly Agent[],
		projects: readonly Project[],
		runtimes: Readonly<Record<string, HmuxAgentRuntimeState | undefined>>,
	): void => {
		let found = false;
		for (const agent of agents) {
			if (agent.provider !== "antigravity") continue;
			const runtime = runtimes[agent.sessionId];
			if (
				runtime?.lifecycle !== "running" ||
				runtime.attention !== "error" ||
				runtime.turnFailure !== undefined ||
				runtime.attentionId === undefined
			) {
				continue;
			}
			if (agentLocation(agent, projects)?.hostId !== undefined) continue;
			const episode = `${runtime.terminalEpoch ?? ""}\n${runtime.attentionId}`;
			if (seen.get(agent.id) === episode) continue;
			seen.set(agent.id, episode);
			found = true;
		}
		if (found) void antigravityUsageCheckAfterError().catch(() => {});
	};
}
