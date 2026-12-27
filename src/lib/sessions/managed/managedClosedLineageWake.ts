import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { assertShowableWithoutProject } from "@/lib/agents/agentRuntimeTransitionTarget";
import { t } from "@/lib/i18n";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeProjectionInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import type { DureAgentRuntimeObservationClient } from "@/lib/ipc/dureAgentRuntimeObservationClient";
import {
	dureBackendCapabilityMissing,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import {
	ManagedRuntimeRecoveryIncompleteError,
	wakeManagedRuntime,
} from "../../../../cli/lib/managed-runtime-recovery.mjs";

/** What a backend must declare to be told how an ended Session goes on. */
const ENDED_CONVERSATION =
	"agent_runtime.hibernate.wake_after_stop.ended_conversation.v1";

/** The refusal for a conversation that isn't the ended Session's. */
const HOST_NAMES_ANOTHER = "agent_runtime_provider_conversation_stale";

type StableRuntime = Extract<
	DureAgentRuntimeProjectionInspectResultV1,
	{ state: "stable" }
>;

export interface ManagedClosedLineageWakeDependencies {
	snapshot(): Pick<ReturnType<typeof useStore.getState>, "agents" | "projects">;
	client(
		backendProfileId: string,
	): Pick<DureAgentRuntimeObservationClient, "inspect" | "hibernate" | "wake">;
	/** Refuses an answer this window could not show, before a write. */
	assertShowable: typeof assertShowableWithoutProject;
	project(agentId: string, runtime: StableRuntime): void;
}

const defaultDependencies: ManagedClosedLineageWakeDependencies = {
	snapshot: () => useStore.getState(),
	client: (profileId) => createDureAgentRuntimeClient({ profileId }),
	assertShowable: assertShowableWithoutProject,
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
	return /^(session_checkout_failed: )?session_checkout_closing\b/.test(
		message,
	);
}

/** Start the exact conversation on a new runtime root through the backend's
 * own hibernate→wake transition, or wake its already dormant source, then
 * project the committed selection. CLI and desktop share the same workflow.
 *
 * Only `failedSessionId`, the Session whose Resume failed, is put to sleep.
 * The backend may run another one for this Agent by now: a second window
 * resumed it, or an earlier try went through after its answer was lost. That
 * one is shown instead, and one in another conversation is left alone.
 *
 * `conversationId` is null for an Agent whose person starts it fresh: this
 * app knows no conversation of it. One the backend knows is started all the
 * same, never dropped. Where the backend knows none either, it is told which
 * one the ended Session had, or that there is none (#4047).
 *
 * The backend refuses that where the Session's Host names another one, such as
 * after a `/clear` this app missed, and records it. An ended SSH Session then
 * starts again on that conversation, the one it ended in.
 * Returns undefined when no backend is known to run this Agent. */
export async function wakeClosedManagedLineage(
	agentId: string,
	conversationId: string | null,
	failedSessionId: string | undefined,
	dependencies: ManagedClosedLineageWakeDependencies = defaultDependencies,
): Promise<StableRuntime | undefined> {
	const snapshot = dependencies.snapshot();
	const agent = snapshot.agents.find((candidate) => candidate.id === agentId);
	const project = snapshot.projects.find(
		(candidate) => candidate.id === agent?.projectId,
	);
	const backendProfileId =
		agent && agentRuntimeTransitionBackendProfileId(agent, project);
	if (!backendProfileId) return undefined;
	const client = dependencies.client(backendProfileId);
	// An Agent on this computer may still run here: hibernating it takes the
	// conversation from its Host, as before.
	const endedRemote = (
		runtime: DureAgentRuntimeProjectionInspectResultV1,
	): runtime is StableRuntime =>
		agent.runtimeBinding?.source === "ssh" &&
		runtime.state === "stable" &&
		runtime.interactionProfile === "native_cli" &&
		runtime.sessionId === failedSessionId;
	const inspect = async () => {
		const observed = await client.inspect(agentId);
		dependencies.assertShowable(agentId, observed, backendProfileId);
		return observed;
	};
	let source = await inspect();
	let conversation = conversationId;
	if (source.state === "stable") {
		const observed = source.providerConversationRef;
		if (
			!endedRemote(source) &&
			observed !== null &&
			conversationId !== null &&
			observed !== conversationId
		) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		if (
			source.interactionProfile !== "native_cli" ||
			source.sessionId !== failedSessionId
		) {
			dependencies.project(agentId, source);
			return source;
		}
		if (endedRemote(source) && observed === null) {
			try {
				const started = await client.hibernate({
					agentId,
					expectedSourceRevision: source.selectionRevision,
					routeAuthority: source.routeAuthority,
					wakeAfterStop: true,
					endedConversation: { id: conversationId },
				});
				if (started.state !== "stable") {
					throw new ManagedRuntimeRecoveryIncompleteError("wake", started);
				}
				dependencies.project(agentId, started);
				return started;
			} catch (cause) {
				if (dureBackendCapabilityMissing(cause, ENDED_CONVERSATION)) {
					throw new Error(t("terminal.recovery.backendOlder"));
				}
				if (!dureBackendRefused(cause, HOST_NAMES_ANOTHER)) throw cause;
				source = await inspect();
				if (!endedRemote(source) || source.providerConversationRef === null) {
					throw cause;
				}
			}
		}
		if (endedRemote(source)) {
			conversation = source.providerConversationRef ?? null;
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
				wake: (dormant) => client.wake(dormant, conversation ?? undefined),
			},
		);
	dependencies.project(agentId, woken);
	return woken;
}
