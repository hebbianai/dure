import { agentLocation } from "@/lib/agents/agentHostReferences";
import { antigravityUsageCheckAfterError } from "@/lib/ipc";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent, Project } from "@/types";

/** The usage check of each provider that reports a usage limit as an error with
 * no reason, which only the account's usage tells apart (#1925). */
const CHECKS: Readonly<Record<string, (() => Promise<void>) | undefined>> = {
	antigravity: () => antigravityUsageCheckAfterError(),
};

/** Asks for a check at the first look at each such error, so its limit shows
 * at once and not at the next scheduled check. Another machine's backend
 * checks its own accounts. */
export function createErrorUsageCheck() {
	const seen = new Map<string, string>();
	return (
		agents: readonly Agent[],
		projects: readonly Project[],
		runtimes: Readonly<Record<string, HmuxAgentRuntimeState | undefined>>,
	): void => {
		const asked = new Set<() => Promise<void>>();
		for (const agent of agents) {
			const check = CHECKS[agent.provider];
			if (!check) continue;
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
			asked.add(check);
		}
		for (const check of asked) void check().catch(() => {});
	};
}
