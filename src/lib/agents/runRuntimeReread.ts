import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const defaults = {
	readAgents: (): readonly Agent[] => useStore.getState().agents,
	inspect: inspectAgentRuntimeProjection,
	project: projectAgentRuntimeTransition,
};

/** Reads a Run's Agent from its backend into the app's record of it when that
 * record refuses the Run as another identity, as after a rehost, switch or
 * move made outside this app (#2905). The backend's runtime is the authority,
 * a caller's request never is. The caller then projects again, synchronously,
 * and what still disagrees is a real conflict (#2877). */
export async function rereadRunOnConflict(
	run: { agentId: string; backendProfileId?: string; operationId?: string },
	project: () => unknown,
	dependencies = defaults,
): Promise<void> {
	try {
		return void project();
	} catch (error) {
		if ((error as { code?: unknown }).code !== "client_agent_identity_conflict")
			return;
	}
	const find = () =>
		dependencies.readAgents().find((agent) => agent.id === run.agentId);
	const current = find();
	const spawn = current?.canonicalSpawn;
	if (
		!spawn ||
		spawn.backendProfileId !== run.backendProfileId ||
		spawn.operationId !== run.operationId
	)
		return;
	const now = await dependencies.inspect({
		agentId: run.agentId,
		backendProfileId: spawn.backendProfileId,
	});
	// A record another writer changed meanwhile is left to that writer.
	if (now.state === "stable" && find() === current)
		dependencies.project(run.agentId, now);
}
