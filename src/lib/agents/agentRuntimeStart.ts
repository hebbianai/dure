import { agentRuntimeRepair } from "@/lib/agents/agentRuntimeRepair";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { isRestartableClosedObservation } from "@/lib/agents/agentRuntimeActionObservation";
import {
	refreshAgentRuntimeRepair,
	resumeAgentRuntimeRepair,
	transitionAgentRuntime,
} from "@/lib/agents/agentRuntimeTransitionAction";
import { assertShowableWithoutProject } from "@/lib/agents/agentRuntimeTransitionTarget";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeProjectionInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { wakeManagedRuntime } from "../../../cli/lib/managed-runtime-recovery.mjs";

/** Starts an Agent that does not run, by what its backend reads its runtime
 * as and in the order `dure runs resume` takes: a hibernated one wakes where
 * it stopped, one whose change is parked for repair restarts as it was before
 * that change, and one its person stopped and kept restarts as the successor
 * of that stop, fenced to the revision and route just read, so that two
 * Resumes start it once. Every Start again and Resume of an Agent that reads
 * as ended asks this first, on the backend the Agent names.
 *
 * Resolves false, having changed nothing, for any other reading: the runtime
 * runs (a Chat whose provider exited is its conversation's to recover), is
 * changing, was removed, or could not be read. A start that fails rejects
 * with its refusal, and what it left parked is recorded for the Agent's
 * repair. */
export async function startStoppedAgentRuntime(
	agentId: string,
	backendProfileId: string,
): Promise<boolean> {
	const client = createDureAgentRuntimeClient({ profileId: backendProfileId });
	const observed = await client.inspect(agentId).catch(() => undefined);
	if (!observed) return false;
	const repair = agentRuntimeRepair(observed);
	if (repair) {
		await resumeAgentRuntimeRepair(agentId, repair);
		return true;
	}
	try {
		if (observed.state === "dormant") {
			assertShowableWithoutProject(agentId, observed, backendProfileId);
			const woken =
				await wakeManagedRuntime<DureAgentRuntimeProjectionInspectResultV1>(
					observed,
					{ wake: (dormant) => client.wake(dormant) },
				);
			followCommittedRuntime(agentId, woken, backendProfileId);
		} else if (isRestartableClosedObservation(observed)) {
			await transitionAgentRuntime({
				agentId,
				backendProfileId,
				targetInteractionProfile: "preserve",
				expectedSourceRevision: observed.source.selectionRevision,
				expectedRouteAuthority: observed.routeAuthority,
			});
		} else return false;
		return true;
	} catch (error) {
		await refreshAgentRuntimeRepair(agentId).catch(() => {});
		throw error;
	}
}

/** The store follows a runtime the backend committed, so the pane attaches
 * to it. A store that moved on in between converges by itself; the Agent
 * runs either way. */
export function followCommittedRuntime(
	agentId: string,
	runtime: Extract<DureAgentRuntimeProjectionInspectResultV1, { state: "stable" }>,
	backendProfileId?: string,
): void {
	try {
		if (backendProfileId === undefined)
			projectAgentRuntimeTransition(agentId, runtime);
		else projectAgentRuntimeTransition(agentId, runtime, backendProfileId);
	} catch (error) {
		console.warn("[agent runtime] projection deferred", { agentId, error });
	}
}
