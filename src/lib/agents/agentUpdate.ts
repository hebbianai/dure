import {
	type AgentRuntimeProjectionProjectV1,
	agentRuntimeTransitionRoute,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import type { HmuxAgentRuntimeState, HmuxSessionSummary } from "@/lib/ipc";
import { isNewerVersion } from "@/lib/updates/version";
import type { Agent } from "@/types";

// "Update agents" (#2694): a terminal agent's Host keeps the Dure build it
// started with, so after an update the agents that were running keep the old
// build and its bugs until they restart. The backend restarts one with a
// single guarded request (`agent_runtime.hibernate` with `wakeAfterStop`): it
// refuses an agent that is not resting, with the reason, and otherwise stops
// it and starts the same conversation on the installed build.

/** Why the backend holds an agent's restart back: the `reasonCode` of its
 * `agent_runtime_source_busy` refusal (`cli/lib/runtime-source-busy.mjs`). */
export type AgentUpdateWaitReason =
	| "agent_working"
	| "agent_background_work"
	| "agent_attention_required"
	| "controller_input_pending"
	| "agent_starting"
	| "agent_state_unavailable"
	| "agent_provider_limit"
	/** Not a backend code: the refusal names scheduled work, and the Host is
	 * too old to say whether anything else runs beside it. */
	| "scheduled_beside_unknown";

const WAIT_REASONS: ReadonlySet<string> = new Set<AgentUpdateWaitReason>([
	"agent_working",
	"agent_background_work",
	"agent_attention_required",
	"controller_input_pending",
	"agent_starting",
	"agent_state_unavailable",
	"agent_provider_limit",
]);

export type AgentUpdateRowState =
	| { kind: "ready"; scheduled: boolean }
	| { kind: "updating" }
	| { kind: "updated" }
	/** `message` stands in for a reason this client does not know. */
	| { kind: "waiting"; reason: AgentUpdateWaitReason | null; message: string }
	/** Refused for good: the agent keeps running on its old build. */
	| { kind: "refused"; message: string }
	/** Stopped, and its start on the new build failed: it is not running. */
	| { kind: "start_failed"; message: string };

export interface AgentUpdateCandidate {
	agentId: string;
	name: string;
	/** The release the agent's Host runs, as a person knows it. */
	fromVersion: string;
}

/** The release a build id names: the id up to `+`. */
export function buildRelease(buildId: string): string {
	return buildId.split("+", 1)[0] ?? buildId;
}

/** The terminal agents on this computer whose healthy Host runs an older
 * release than `installedVersion` and that the backend can restart, by name.
 * Hmux calls every other build `compatible_old_healthy`, a newer one after a
 * downgrade too, so the release decides; a Host it cannot reach is
 * recovery's, not an update's. */
export function olderLocalAgents(
	agents: readonly Agent[],
	projects: readonly AgentRuntimeProjectionProjectV1[],
	sessions: Readonly<Record<string, HmuxSessionSummary>>,
	installedVersion: string,
): AgentUpdateCandidate[] {
	return agents
		.flatMap((agent) => {
			const binding = agent.runtimeBinding;
			if (
				binding?.runtime !== "hmux_managed_v1" ||
				binding.source !== "local" ||
				binding.sessionId !== agent.sessionId ||
				agent.interactionProfile !== undefined
			) {
				return [];
			}
			const session =
				sessions[hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)];
			const project = projects.find(
				(candidate) => candidate.id === agent.projectId,
			);
			if (
				session?.sessionClass !== "managed" ||
				session.lifecycle !== "ready" ||
				session.health !== "compatible_old_healthy" ||
				!session.hostBuildVersion ||
				!agentRuntimeTransitionRoute(agent, project)
			) {
				return [];
			}
			const fromVersion = buildRelease(session.hostBuildVersion);
			if (!isNewerVersion(installedVersion, fromVersion)) return [];
			return [
				{
					agentId: agent.id,
					name: agent.name.trim() || agent.id,
					fromVersion,
				},
			];
		})
		.sort((left, right) => left.name.localeCompare(right.name));
}

function waiting(reason: AgentUpdateWaitReason): AgentUpdateRowState {
	return { kind: "waiting", reason, message: "" };
}

/** What a row says before the backend has answered for it: the Host's own
 * report, read as the backend's admission reads it. Only the backend decides;
 * an unobserved agent reads as ready and its refusal corrects it. */
export function restingState(
	runtime: HmuxAgentRuntimeState | undefined,
): AgentUpdateRowState {
	if (runtime?.lifecycle === "starting") return waiting("agent_starting");
	if (
		runtime?.attention === "input_required" ||
		runtime?.attention === "approval_required"
	) {
		return waiting("agent_attention_required");
	}
	if (runtime?.activity === "working") {
		if (runtime.scheduledOnly) return { kind: "ready", scheduled: true };
		return waiting(
			runtime.backgroundWork ? "agent_background_work" : "agent_working",
		);
	}
	return { kind: "ready", scheduled: false };
}

/** Whether a refusal's `backgroundWork` names scheduled work without saying
 * whether only that is pending, which a Host too old to tell leaves out. */
function scheduledBesideUnknown(backgroundWork: unknown): boolean {
	if (!backgroundWork || typeof backgroundWork !== "object") return false;
	const { scheduled, scheduledOnly } = backgroundWork as Record<string, unknown>;
	return (
		Array.isArray(scheduled) &&
		scheduled.length > 0 &&
		typeof scheduledOnly !== "boolean"
	);
}

/** A busy refusal's row, from its `reasonCode` and `backgroundWork`. A reason
 * that only says the agent moved between two looks waits like a turn; one
 * this client does not know shows its message. */
export function refusedForNow(
	reasonCode: unknown,
	message: string,
	backgroundWork?: unknown,
): AgentUpdateRowState {
	if (
		(reasonCode === "agent_working" ||
			reasonCode === "agent_background_work") &&
		scheduledBesideUnknown(backgroundWork)
	) {
		return waiting("scheduled_beside_unknown");
	}
	if (reasonCode === "agent_observation_changed") return waiting("agent_working");
	return typeof reasonCode === "string" && WAIT_REASONS.has(reasonCode)
		? waiting(reasonCode as AgentUpdateWaitReason)
		: { kind: "waiting", reason: null, message };
}

/** A row the run still has to take. */
export function isPending(state: AgentUpdateRowState): boolean {
	return state.kind === "ready" || state.kind === "waiting";
}

/** The order the run takes `agentIds` in: as listed, with the agents in a
 * focused pane last, so the one being looked at restarts after the rest. */
export function updateOrder(
	agentIds: readonly string[],
	focused: ReadonlySet<string>,
): string[] {
	return [
		...agentIds.filter((id) => !focused.has(id)),
		...agentIds.filter((id) => focused.has(id)),
	];
}

export interface AgentUpdateCounts {
	total: number;
	updated: number;
	waiting: number;
}

export function agentUpdateCounts(
	states: readonly AgentUpdateRowState[],
): AgentUpdateCounts {
	return {
		total: states.length,
		updated: states.filter((state) => state.kind === "updated").length,
		waiting: states.filter(isPending).length,
	};
}
