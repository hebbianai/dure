import { beginManagedRuntimeEnsure } from "@/lib/sessions/launch/managedRuntimeEnsure";
import { MANAGED_BOOTSTRAP_GEOMETRY } from "@/lib/sessions/managed/managedAgentRuntime";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** True while no create of the Agent's managed session reached its Host. An
 * SSH binding takes its Host generation from the first create receipt; one
 * without it names a session that was never created: Add Agent registered the
 * Agent and its worktree, then the start failed (the CLI missing on the Host,
 * no credential there), or the record predates managed sessions. A local
 * create replays its own idempotent key on every attempt, so a local Agent
 * never waits here. */
export function managedAgentAwaitsFirstStart(agent: Agent): boolean {
	const binding = agent.runtimeBinding;
	return (
		binding?.runtime === "hmux_managed_v1" &&
		binding.source === "ssh" &&
		!binding.stopFence
	);
}

/** Starts the Agent's never-created session the way Add Agent's Try again
 * does: the same Agent, create key and worktree, through its binding's own
 * adapter. Resolves true once the create receipt is committed to the Agent's
 * binding, and false at once when there was nothing to start. */
export async function startManagedAgentFirstSession(
	agentId: string,
): Promise<boolean> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	if (!agent || !managedAgentAwaitsFirstStart(agent)) return false;
	const operation = beginManagedRuntimeEnsure(
		agent,
		MANAGED_BOOTSTRAP_GEOMETRY,
	);
	await operation?.receipt;
	return operation !== undefined;
}
