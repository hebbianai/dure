import { agentRuntimeTransitionRoute } from "@/lib/agents/agentRuntimeProfileSwitch";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeProjectionInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import type { DureAgentRuntimeObservationClient } from "@/lib/ipc/dureAgentRuntimeObservationClient";
import { useStore } from "@/store";
import { wakeManagedRuntime } from "../../../../cli/lib/managed-runtime-recovery.mjs";

type StableRuntime = Extract<
	DureAgentRuntimeProjectionInspectResultV1,
	{ state: "stable" }
>;

export interface ManagedClosedLineageWakeDependencies {
	snapshot(): Pick<ReturnType<typeof useStore.getState>, "agents" | "projects">;
	client(
		backendProfileId: string,
	): Pick<DureAgentRuntimeObservationClient, "inspect" | "hibernate" | "wake">;
	project(agentId: string, runtime: StableRuntime): void;
}

const defaultDependencies: ManagedClosedLineageWakeDependencies = {
	snapshot: () => useStore.getState(),
	client: (profileId) => createDureAgentRuntimeClient({ profileId }),
	project: (agentId, runtime) => {
		projectAgentRuntimeTransition(agentId, runtime);
	},
};

/** An exact Resume advances the source lineage. Once a product operation has
 * closed that lineage's checkout claim (an earlier Resume replaced it and the
 * replacement then failed before publication), no retry can advance it. */
export function isClosedManagedSourceLineage(error: unknown): boolean {
	const message = error instanceof Error ? error.message : String(error);
	// Over SSH the Host's helper puts its own code first.
	return /^(session_checkout_failed: )?session_checkout_closing\b/.test(message);
}

/** Start the exact conversation on a new runtime root through the backend's
 * own hibernate→wake transition, or wake its already dormant source, then
 * project the committed selection. CLI and desktop share the same workflow.
 *
 * Only `failedSessionId`, the Session whose Resume failed, is put to sleep.
 * The backend may run another one for this Agent by now: a second window
 * resumed it, or an earlier try went through after its answer was lost. That
 * one is shown instead, and one in another conversation is left alone.
 * Returns undefined when this Agent has no backend runtime route. */
export async function wakeClosedManagedLineage(
	agentId: string,
	conversationId: string,
	failedSessionId: string | undefined,
	dependencies: ManagedClosedLineageWakeDependencies = defaultDependencies,
): Promise<StableRuntime | undefined> {
	const snapshot = dependencies.snapshot();
	const agent = snapshot.agents.find((candidate) => candidate.id === agentId);
	const project = snapshot.projects.find(
		(candidate) => candidate.id === agent?.projectId,
	);
	const route = agent && agentRuntimeTransitionRoute(agent, project);
	if (!route) return undefined;
	const client = dependencies.client(route.backendProfileId);
	const source = await client.inspect(agentId);
	if (source.state === "stable") {
		const observed = source.providerConversationRef;
		if (observed !== null && observed !== conversationId) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		if (
			source.interactionProfile !== "native_cli" ||
			source.sessionId !== failedSessionId
		) {
			dependencies.project(agentId, source);
			return source;
		}
	}
	const woken =
		await wakeManagedRuntime<DureAgentRuntimeProjectionInspectResultV1>(
			source,
			{
				hibernate: (selected) =>
					client.hibernate({
						agentId,
						expectedSourceRevision: selected.selectionRevision,
						routeAuthority: selected.routeAuthority,
					}),
				wake: (dormant) => client.wake(dormant, conversationId),
			},
		);
	dependencies.project(agentId, woken);
	return woken;
}
