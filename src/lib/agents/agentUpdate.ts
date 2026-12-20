import {
	type AgentRuntimeProjectionProjectV1,
	agentRuntimeTransitionRoute,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	type AgentRuntimeRepairCause,
	agentRuntimeFailureCause,
} from "@/lib/agents/agentRuntimeRepair";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import type { HmuxAgentRuntimeState, HmuxSessionSummary } from "@/lib/ipc";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import type {
	AgentHostAsk,
	BackendHostReads,
} from "@/lib/agents/agentHostBuildRead";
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
	| "scheduled_beside_unknown"
	/** Not a backend code: a restart asked to wait for the agent's scheduled
	 * tasks was refused for them alone. It waits for the person. */
	| "scheduled_tasks"
	/** Not backend codes: the person queued an account switch or a move to
	 * Chat for when the agent rests. That restarts it on the installed
	 * release itself, and a restart first would undo it. */
	| "account_switch_pending"
	| "chat_move_pending";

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
	/** Not restarted, and known to keep running on its old build. */
	| { kind: "refused"; message: string }
	/** Not running: stopped without starting on the new build, or found so.
	 * The run stops at it. */
	| { kind: "start_failed"; cause: AgentUpdateStopCause }
	/** The answer to its restart was lost or unclear, and the backend can't
	 * say yet whether it restarted. The run waits at it and looks again;
	 * `sourceRevision` is the runtime it was asked to leave. */
	| { kind: "checking"; sourceRevision: number | null; message: string };

/** A row's state as a script reads it: its kind, and why it waits. Not its
 * message, which can carry the backend's own text. */
export function agentUpdateStateValue(rowState: AgentUpdateRowState): {
	state: AgentUpdateRowState["kind"];
	reason?: AgentUpdateWaitReason | null;
} {
	return rowState.kind === "waiting"
		? { state: "waiting", reason: rowState.reason }
		: { state: rowState.kind };
}

/** Why a stopped agent isn't running: its sign-in or its start, as the
 * pane's repair reads it; `cannot_restart` when Dure can't restart it at
 * all; `null` when nothing says. */
export type AgentUpdateStopCause =
	| AgentRuntimeRepairCause
	| "cannot_restart"
	| null;

export interface AgentUpdateCandidate {
	agentId: string;
	/** The session counted as older; another one runs a newer Host. */
	sessionId: string;
	name: string;
	/** The release the agent's Host runs, as a person knows it. */
	fromVersion: string;
	/** The release a restart starts it on: the installed one when it was
	 * counted. */
	toVersion: string;
	/** Its restart waits for its scheduled tasks, as the automatic run asks
	 * (`scheduledWorkHolds`); a person's click carries them over instead. */
	scheduledWorkHolds?: boolean;
}

/** The release a build id names: the id up to `+`. */
export function buildRelease(buildId: string): string {
	return buildId.split("+", 1)[0] ?? buildId;
}

/** The terminal agents on this computer whose healthy Host runs an older
 * release than `installedVersion` and that the backend can restart, by name. */
export function olderLocalAgents(
	agents: readonly Agent[],
	projects: readonly AgentRuntimeProjectionProjectV1[],
	sessions: Readonly<Record<string, HmuxSessionSummary>>,
	installedVersion: string,
): AgentUpdateCandidate[] {
	return agents
		.flatMap((agent) => {
			const candidate = olderLocalAgent(
				agent,
				projects.find((project) => project.id === agent.projectId),
				agentSessionSummary(agent, sessions),
				installedVersion,
			);
			return candidate ? [candidate] : [];
		})
		.sort((left, right) => left.name.localeCompare(right.name));
}

/** The session record of `agent`'s Hmux binding. */
export function agentSessionSummary(
	agent: Agent,
	sessions: Readonly<Record<string, HmuxSessionSummary>>,
): HmuxSessionSummary | undefined {
	const binding = agent.runtimeBinding;
	return binding?.runtime === "hmux_managed_v1"
		? sessions[hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)]
		: undefined;
}

/** `agent`'s update, when its healthy Host on this computer runs an older
 * release than `installedVersion` and the backend can restart it; `session`
 * is its binding's record. Hmux calls every other build
 * `compatible_old_healthy`, a newer one after a downgrade too, so the
 * release decides; a Host it cannot reach is recovery's, not an update's. */
export function olderLocalAgent(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
	session: HmuxSessionSummary | undefined,
	installedVersion: string,
): AgentUpdateCandidate | undefined {
	const binding = agent.runtimeBinding;
	if (
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "local" ||
		binding.sessionId !== agent.sessionId ||
		agent.interactionProfile !== undefined ||
		session?.sessionClass !== "managed" ||
		session.lifecycle !== "ready" ||
		session.health !== "compatible_old_healthy" ||
		!session.hostBuildVersion ||
		!agentRuntimeTransitionRoute(agent, project)
	) {
		return undefined;
	}
	const fromVersion = buildRelease(session.hostBuildVersion);
	if (!isNewerVersion(installedVersion, fromVersion)) return undefined;
	return {
		agentId: agent.id,
		sessionId: binding.sessionId,
		name: agent.name.trim() || agent.id,
		fromVersion,
		toVersion: installedVersion,
	};
}

/** The session Update agents asks `agent`'s backend about, with that
 * backend's profile: a terminal agent on this computer that the backend can
 * restart. */
export function agentHostAsk(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
): { profileId: string; ask: AgentHostAsk } | undefined {
	const binding = agent.runtimeBinding;
	if (
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "local" ||
		binding.sessionId !== agent.sessionId ||
		agent.interactionProfile !== undefined
	) {
		return undefined;
	}
	const route = agentRuntimeTransitionRoute(agent, project);
	return route
		? {
				profileId: route.backendProfileId,
				ask: {
					agentId: agent.id,
					sessionId: binding.sessionId,
					workspaceId: binding.workspaceId,
				},
			}
		: undefined;
}

/** `agent`'s update, when the backend that owns it last listed its session
 * (`reads`) with a live Host on an older release than the one that backend
 * starts Hosts on (`releases`, by backend profile). A read about another
 * session than the agent's now says nothing of it. */
export function olderAgent(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
	reads: Readonly<Record<string, BackendHostReads>>,
	releases: Readonly<Record<string, string>>,
): AgentUpdateCandidate | undefined {
	const owner = agentHostAsk(agent, project);
	if (!owner) return undefined;
	const toVersion = releases[owner.profileId];
	const read = reads[owner.profileId]?.agents[agent.id];
	if (
		toVersion === undefined ||
		read === undefined ||
		read.sessionId !== owner.ask.sessionId ||
		read.workspaceId !== owner.ask.workspaceId ||
		read.build.kind !== "running" ||
		!isNewerVersion(toVersion, read.build.release)
	) {
		return undefined;
	}
	return {
		agentId: agent.id,
		sessionId: owner.ask.sessionId,
		name: agent.name.trim() || agent.id,
		fromVersion: read.build.release,
		toVersion,
	};
}

/** The agents `olderAgent` counts, by name. */
export function olderAgents(
	agents: readonly Agent[],
	projects: readonly AgentRuntimeProjectionProjectV1[],
	reads: Readonly<Record<string, BackendHostReads>>,
	releases: Readonly<Record<string, string>>,
): AgentUpdateCandidate[] {
	return agents
		.flatMap((agent) => {
			const candidate = olderAgent(
				agent,
				projects.find((project) => project.id === agent.projectId),
				reads,
				releases,
			);
			return candidate ? [candidate] : [];
		})
		.sort((left, right) => left.name.localeCompare(right.name));
}

function waiting(reason: AgentUpdateWaitReason): AgentUpdateRowState {
	return { kind: "waiting", reason, message: "" };
}

/** A change the person queued for when `agent` rests, which the update
 * waits for; null when there is none. */
export function queuedChange(
	agent:
		| Pick<Agent, "pendingCredentialSwitch" | "pendingChatHandover">
		| undefined,
): AgentUpdateRowState | null {
	if (agent?.pendingCredentialSwitch) return waiting("account_switch_pending");
	if (agent?.pendingChatHandover) return waiting("chat_move_pending");
	return null;
}

/** What a row says before the backend has answered for it: a change queued
 * for `agent`, else its Host's own report, read as the backend's admission
 * reads it. Only the backend decides; an unobserved agent reads as ready and
 * its refusal corrects it. */
export function restingState(
	runtime: HmuxAgentRuntimeState | undefined,
	agent?: Pick<Agent, "pendingCredentialSwitch" | "pendingChatHandover">,
): AgentUpdateRowState {
	const queued = queuedChange(agent);
	if (queued) return queued;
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

/** What a refusal's `backgroundWork` says of scheduled work: `only` when it
 * alone holds the agent, `unknown` when it names some without saying
 * whether only that is pending, which a Host too old to tell leaves out. */
function scheduledWork(backgroundWork: unknown): "only" | "unknown" | null {
	if (!backgroundWork || typeof backgroundWork !== "object") return null;
	const { scheduled, scheduledOnly } = backgroundWork as Record<
		string,
		unknown
	>;
	if (scheduledOnly === true) return "only";
	return Array.isArray(scheduled) &&
		scheduled.length > 0 &&
		typeof scheduledOnly !== "boolean"
		? "unknown"
		: null;
}

/** A busy refusal's row, from its `reasonCode` and `backgroundWork`. A reason
 * that only says the agent moved between two looks waits like a turn; one
 * this client does not know shows its message. Scheduled tasks alone hold
 * only a restart asked to wait for them (`scheduledWorkHolds`). */
export function refusedForNow(
	reasonCode: unknown,
	message: string,
	backgroundWork?: unknown,
	scheduledWorkHolds = false,
): AgentUpdateRowState {
	if (
		reasonCode === "agent_working" ||
		reasonCode === "agent_background_work"
	) {
		const scheduled = scheduledWork(backgroundWork);
		if (scheduled === "only" && scheduledWorkHolds)
			return waiting("scheduled_tasks");
		if (scheduled === "unknown") return waiting("scheduled_beside_unknown");
	}
	if (reasonCode === "agent_observation_changed")
		return waiting("agent_working");
	return typeof reasonCode === "string" && WAIT_REASONS.has(reasonCode)
		? waiting(reasonCode as AgentUpdateWaitReason)
		: { kind: "waiting", reason: null, message };
}

/** A row the run still has to take. */
export function isPending(state: AgentUpdateRowState): boolean {
	return state.kind === "ready" || state.kind === "waiting";
}

/** A row the run stops at until it is resolved. */
export function holdsRun(state: AgentUpdateRowState): boolean {
	return state.kind === "start_failed" || state.kind === "checking";
}

/** What an agent reads as after a restart whose answer said nothing sure:
 * running on the runtime it was asked to leave (`sourceRevision`), not
 * updated, with `message`; running on a newer one, updated; stopped or
 * parked, not running; still changing, not known yet. `null` revision: any
 * running runtime is a new one, as after a start. */
export function afterRestart(
	observed: DureAgentRuntimeProjectionInspectResultV1,
	sourceRevision: number | null,
	message: string,
): AgentUpdateRowState {
	switch (observed.state) {
		case "stable":
			return observed.selectionRevision === sourceRevision
				? { kind: "refused", message }
				: { kind: "updated" };
		case "dormant":
			return { kind: "start_failed", cause: null };
		case "repair_required":
			return {
				kind: "start_failed",
				cause: agentRuntimeFailureCause(observed.failureKind),
			};
		case "transitioning":
			return { kind: "checking", sourceRevision, message };
		default:
			return { kind: "start_failed", cause: "cannot_restart" };
	}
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

/** What holds an agent until the person acts, not until it rests: its
 * scheduled tasks (a recurring one never ends), its unsent text, or a
 * question or approval. */
const WAITS_FOR_PERSON: ReadonlySet<AgentUpdateWaitReason | null> =
	new Set<AgentUpdateWaitReason>([
		"scheduled_tasks",
		"controller_input_pending",
		"agent_attention_required",
	]);

/** A row that waits for the person, not for its agent to rest. */
function waitsForPerson(state: AgentUpdateRowState): boolean {
	return state.kind === "waiting" && WAITS_FOR_PERSON.has(state.reason);
}

export interface AgentUpdateCounts {
	total: number;
	updated: number;
	/** Rows that wait until their agent rests. */
	waiting: number;
	/** Rows that wait for the person. */
	waitingForYou: number;
}

export function agentUpdateCounts(
	states: readonly AgentUpdateRowState[],
): AgentUpdateCounts {
	const forYou = states.filter(waitsForPerson).length;
	return {
		total: states.length,
		updated: states.filter((state) => state.kind === "updated").length,
		waiting:
			states.filter((state) => state.kind === "waiting").length - forYou,
		waitingForYou: forYou,
	};
}

/** Where a run the app started by itself stands, for its card: `going`
 * while some agent is updating or waits to rest; `left` once the agents not
 * updated are left to the person; `done` once every agent is updated. */
export function automaticAgentUpdateStage(
	states: readonly AgentUpdateRowState[],
): "going" | "left" | "done" {
	if (
		states.some(
			(state) =>
				state.kind === "ready" ||
				state.kind === "updating" ||
				state.kind === "checking" ||
				(state.kind === "waiting" && !waitsForPerson(state)),
		)
	)
		return "going";
	return states.every((state) => state.kind === "updated") ? "done" : "left";
}
