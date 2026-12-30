import { hostWaitOf, waitsInTerminal } from "@/lib/agents/inputReason";
import { isActiveProvider } from "@/lib/agents/providerCatalog";
import {
	type AgentRuntimeProjectionProjectV1,
	agentRuntimeTransitionRoute,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	type AgentRuntimeRepairCause,
	agentRuntimeFailureCause,
	accountOf,
	agentRuntimeFailureCheck,
} from "@/lib/agents/agentRuntimeRepair";
import { cannotResumeCloudChat } from "@/lib/agents/chat/conversationPresentationState";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import type { HmuxStateInput } from "@/lib/agents/agentStateModel";
import {
	hmuxManagedGeneration,
	sameHmuxManagedGeneration,
} from "@/lib/hmux/identity/hmuxManagedGeneration";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { isNewerVersion } from "@/lib/updates/version";
import type { Agent, HmuxManagedStopFenceV1 } from "@/types";
import type {
	AgreedProcessesV1,
	BackgroundProcessV1,
} from "../../../cli/lib/contracts/agent-runtime.mjs";

// "Update agents" (#2694): a terminal agent's Host keeps the Dure build it
// started with, so after an update the agents that were running keep the old
// build and its bugs until they restart. The backend restarts one with a
// single guarded request (`agent_runtime.hibernate` with `wakeAfterStop`): it
// refuses an agent that is not resting, with the reason, and otherwise stops
// it and starts it on the installed build: in the same conversation, or fresh
// for one never given a message (#2821).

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
	/** Not a backend code: background work holds the agent, and it was asked
	 * to end it for this release (`agentUpdateAsk`). */
	| "asked_to_finish"
	/** Not a backend code: the restart of an agent asked to end its work was
	 * refused for no known reason, and the run tries it again. */
	| "trying_again"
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

type ResumedTerminal = { sessionId: string; terminalEpoch: string };

export type AgentUpdateRowState =
	| { kind: "ready"; scheduled: boolean }
	| { kind: "updating" }
	/** `untold`: it was asked to end its background work for the restart, and
	 * the message to start it again didn't reach it so far. */
	| {
			kind: "updated";
			/** The terminal that resumed the conversation, for its startup wait. */
			resumed?: ResumedTerminal;
			/** Display only. The restart itself succeeded and must never be retried. */
			waitingForAnswer?: true;
			untold?: true;
			/** What became of the processes the person agreed to lose by it. */
			agreed?: AgreedProcessesV1;
	  }
	/** `message` stands in for a reason this client does not know: a
	 * sentence of the app's, or none. */
	| { kind: "waiting"; reason: AgentUpdateWaitReason | null; message: string }
	/** Not restarted, and known to keep running on its old build. `message`
	 * is the app's sentence for why, or none; never the backend's text. */
	| { kind: "refused"; message: string }
	/** Not running: stopped without starting on the new build, or found so.
	 * The run stops at it. */
	| {
			kind: "start_failed";
			cause: AgentUpdateStopCause;
			/** The check of the account's folder behind a `sign_in` cause,
			 * when the app words it (agentRuntimeFailureCheck), and the account
			 * whose login failed it: its credential reference, `null` for the
			 * provider's own login. */
			check?: string;
			account?: string | null;
	  }
	/** The answer to its restart was lost or unclear, and the backend can't
	 * say yet whether it restarted. The run waits at it and looks again;
	 * `sourceRevision` is the runtime it was asked to leave. */
	| { kind: "checking"; sourceRevision: number | null; message: string };

/** A row's state as a script reads it: its kind, and why it waits. Not its
 * message, which is copy in the person's language. */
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
	/** The backend that owns the agent, which restarts it. */
	profileId: string;
	/** The SSH Host the agent runs on; absent on this computer. */
	hostId?: string;
	/** On macOS, whether this agent's live Host runs under Dure's pre-signed
	 * session starter (`launchd_starter`), so app updates do not interrupt its
	 * local network access (#4060). Absent for remote agents, direct launches,
	 * and backends predating the field. */
	hostLaunchMode?: "launchd_starter";
	/** The release the agent's Host runs, as a person knows it. */
	fromVersion: string;
	/** The release a restart starts it on: the installed one when it was
	 * counted. */
	toVersion: string;
	/** Its restart waits for its scheduled tasks, as the automatic run asks
	 * (`scheduledWorkHolds`); a person's click carries them over instead. */
	scheduledWorkHolds?: boolean;
	/** One-shot override requested by the person to restart an agent whose
	 * foreground turn ended and only background work remains. */
	stopBackgroundWork?: boolean;
	/** The processes that restart stops, exactly as the person read them. */
	stopProcesses?: readonly BackgroundProcessV1[];
	/** The person restarts this agent by itself, a Chat too, on whatever
	 * release its backend runs. It is no update: Update agents doesn't list
	 * or count it, and the run lets go of it once its restart is answered. */
	restart?: true;
}

/** One agent's session, as its backend is asked about it, with the Host
 * generation the agent had then (its binding's stop fence, when it has one). */
export interface AgentHostAsk {
	agentId: string;
	sessionId: string;
	workspaceId: string;
	stopFence?: HmuxManagedStopFenceV1;
}

/** What a backend's list said of one asked session:
 * - `running`: a live Host on that Dure release;
 * - `stopped`: probed, and no live Host runs it;
 * - `unprobed`: not probed, or not in the answer: asked again at the next
 *   watch pass;
 * - `unreleased`: a live Host on a build that isn't a Dure release. */
export type AgentHostBuild =
	| {
			readonly kind: "running";
			readonly release: string;
			readonly hostLaunchMode?: "launchd_starter";
	  }
	| { readonly kind: "stopped" }
	| { readonly kind: "unprobed" }
	| { readonly kind: "unreleased" };

/** What one read said of one agent, with what it was asked about. */
export type AgentHostRead = AgentHostAsk & { readonly build: AgentHostBuild };

/** One backend's last answer, by agent. `readAgain`: its last read failed,
 * and `agents` is from the one before, or it left an asked session
 * unprobed. */
export interface BackendHostReads {
	readonly agents: Readonly<Record<string, AgentHostRead>>;
	readonly readAgain: boolean;
}

/** The release a build id names: the id up to `+`. */
export function buildRelease(buildId: string): string {
	return buildId.split("+", 1)[0] ?? buildId;
}

/** The session Update agents asks `agent`'s backend about, with that
 * backend's profile, the SSH Host it runs on, and the agent's Host
 * generation: a terminal agent, on this computer or a server, that its
 * backend can restart. */
export function agentHostAsk(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
): { profileId: string; hostId?: string; ask: AgentHostAsk } | undefined {
	const binding = agent.runtimeBinding;
	if (
		binding?.runtime !== "hmux_managed_v1" ||
		binding.sessionId !== agent.sessionId ||
		agent.interactionProfile !== undefined
	) {
		return undefined;
	}
	const route = agentRuntimeTransitionRoute(agent, project);
	return route
		? {
				profileId: route.backendProfileId,
				...(binding.source === "ssh" ? { hostId: binding.hostId } : {}),
				ask: {
					agentId: agent.id,
					sessionId: binding.sessionId,
					workspaceId: binding.workspaceId,
					...(binding.stopFence
						? { stopFence: hmuxManagedGeneration(binding.stopFence) }
						: {}),
				},
			}
		: undefined;
}

/** `agent`'s update, when the backend that owns it last listed its session
 * (`reads`) with a live Host on an older release than the one that backend
 * starts Hosts on (`releases`, by backend profile). A read about another
 * session or Host than the agent's now says nothing of it. */
export function olderAgent(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
	reads: Readonly<Record<string, BackendHostReads>>,
	releases: Readonly<Record<string, string>>,
): AgentUpdateCandidate | undefined {
	if (!isActiveProvider(agent.provider)) return undefined;
	const owner = agentHostAsk(agent, project);
	if (!owner) return undefined;
	const toVersion = releases[owner.profileId];
	const read = reads[owner.profileId]?.agents[agent.id];
	if (
		toVersion === undefined ||
		read === undefined ||
		read.sessionId !== owner.ask.sessionId ||
		read.workspaceId !== owner.ask.workspaceId ||
		!sameHmuxManagedGeneration(read.stopFence, owner.ask.stopFence) ||
		read.build.kind !== "running" ||
		!isNewerVersion(toVersion, read.build.release)
	) {
		return undefined;
	}
	return {
		agentId: agent.id,
		sessionId: owner.ask.sessionId,
		name: agentDisplayName(agent).trim() || agent.id,
		profileId: owner.profileId,
		...(owner.hostId === undefined ? {} : { hostId: owner.hostId }),
		...(read.build.hostLaunchMode === undefined
			? {}
			: { hostLaunchMode: read.build.hostLaunchMode }),
		fromVersion: read.build.release,
		toVersion,
	};
}

/** `agent`'s own restart, a terminal or a Chat, while a restart reaches the
 * backend that owns it (`releases`, by backend profile). None while a change
 * the person queued restarts the agent anyway. */
export function agentRestart(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
	releases: Readonly<Record<string, string>>,
): AgentUpdateCandidate | undefined {
	if (!isActiveProvider(agent.provider)) return undefined;
	const profileId = agentRuntimeTransitionRoute(agent, project)?.backendProfileId;
	const release = profileId === undefined ? undefined : releases[profileId];
	if (
		profileId === undefined ||
		release === undefined ||
		queuedChange(agent) ||
		cannotResumeCloudChat(agent)
	)
		return undefined;
	return {
		agentId: agent.id,
		sessionId: agent.sessionId,
		name: agentDisplayName(agent).trim() || agent.id,
		profileId,
		fromVersion: release,
		toVersion: release,
		restart: true,
	};
}

/** What a backend declares when Update agents can read which Dure its
 * agents' Hosts run, asking for their sessions first, and restart them on
 * its own release. */
const AGENT_UPDATE_CAPABILITIES: readonly string[] = [
	"sessions.list",
	"sessions.list.bounded_catalog_v1",
	"agent_runtime.hibernate.wake_after_stop.v1",
];

/** The release each backend starts Hosts on, by backend profile, for the
 * backends a restart reaches it on: this computer's while it is current
 * with this app; a server's while it reports its release, current or behind
 * this app, and declares what Update agents asks of it (`profiles`). */
export function agentUpdateReleases(
	local: BackendStatus | null,
	servers: readonly BackendStatus[],
	profiles: readonly DureBackendProfileSummary[],
): Record<string, string> {
	const releases: Record<string, string> = {};
	if (local?.kind === "current") releases[local.profileId] = local.version;
	for (const server of servers) {
		if (server.kind !== "current" && server.kind !== "behind") continue;
		const profile = profiles.find((one) => one.id === server.profileId);
		if (
			profile?.protocolSupported &&
			AGENT_UPDATE_CAPABILITIES.every(
				(capability) => !profile.missingCapabilities.includes(capability),
			)
		) {
			releases[server.profileId] = server.version;
		}
	}
	return releases;
}

/** The SSH Hosts of the servers that own an agent Update agents could
 * restart, but whose agents it can't count now: the server has no release a
 * restart reaches (as while it is unreachable, waiting, replaced or not
 * pinned), or its last read failed, left an agent unprobed or hasn't
 * answered yet. Their agents count as neither older nor up to date. A read
 * follows each change of the server's release, so an agent that read
 * doesn't list, or lists with another session, started since on that
 * release. Each Host once, in the order of `agents`. */
export function uncheckedServers(
	agents: readonly Agent[],
	projects: readonly AgentRuntimeProjectionProjectV1[],
	reads: Readonly<Record<string, BackendHostReads>>,
	releases: Readonly<Record<string, string>>,
): string[] {
	const hosts = new Set<string>();
	for (const agent of agents) {
		const owner = agentHostAsk(
			agent,
			projects.find((project) => project.id === agent.projectId),
		);
		if (owner?.hostId === undefined) continue;
		const read = reads[owner.profileId];
		if (
			releases[owner.profileId] === undefined ||
			read === undefined ||
			read.readAgain
		) {
			hosts.add(owner.hostId);
		}
	}
	return [...hosts];
}

/** The release each of `rows` goes to, when it is the same one; null when
 * they go to more than one, or there are none. */
export function oneRelease(
	rows: readonly Pick<AgentUpdateCandidate, "toVersion">[],
): string | null {
	const releases = new Set(rows.map((row) => row.toVersion));
	return releases.size === 1 ? ([...releases][0] ?? null) : null;
}

/** The list's order, the same before, during and after a run: this
 * computer's agents first, then each server's, the servers by name
 * (`serverName` of the SSH Host) and the agents by name within each. */
export function agentUpdateListOrder<
	Row extends Pick<AgentUpdateCandidate, "name" | "hostId">,
>(rows: readonly Row[], serverName: (hostId: string) => string): Row[] {
	const place = (row: Row): readonly [string, string] | null =>
		row.hostId === undefined ? null : [serverName(row.hostId), row.hostId];
	return [...rows].sort((left, right) => {
		const [a, b] = [place(left), place(right)];
		if (a === null || b === null) {
			if (a !== b) return a === null ? -1 : 1;
		} else {
			const byServer = a[0].localeCompare(b[0]) || a[1].localeCompare(b[1]);
			if (byServer !== 0) return byServer;
		}
		return left.name.localeCompare(right.name);
	});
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
	agent: Pick<Agent, "atRest" | "pendingCredentialSwitch"> | undefined,
): AgentUpdateRowState | null {
	const change = agentWaitingChange(agent);
	// One its backend ended without applying no longer waits.
	if (!change || (change.owner === "backend" && change.cause !== undefined)) {
		return null;
	}
	return waiting(
		change.account || change.model || change.effort || change.moveTo
			? "account_switch_pending"
			: "chat_move_pending",
	);
}

/** What a row says before the backend has answered for it: a change queued
 * for `agent`, else its Host's own report, read as the backend's admission
 * reads it. Only the backend decides; an unobserved agent reads as ready and
 * its refusal corrects it. */
export function restingState(
	runtime:
		| (Pick<
				HmuxStateInput,
				"lifecycle" | "activity" | "attention" | "backgroundWork"
		  > &
				Pick<HmuxAgentRuntimeState, "scheduledOnly">)
		| undefined,
	agent?: Pick<Agent, "atRest" | "pendingCredentialSwitch">,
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
 * alone holds the agent, `beside` when it holds it beside other work, and
 * `unknown` when it names some without saying whether only that is pending,
 * which a Host too old to tell leaves out. */
function scheduledWork(
	backgroundWork: unknown,
): "only" | "beside" | "unknown" | null {
	if (!backgroundWork || typeof backgroundWork !== "object") return null;
	const { scheduled, scheduledOnly } = backgroundWork as Record<
		string,
		unknown
	>;
	if (scheduledOnly === true) return "only";
	if (!Array.isArray(scheduled) || scheduled.length === 0) return null;
	return typeof scheduledOnly === "boolean" ? "beside" : "unknown";
}

/** A busy refusal's row, from its `reasonCode` and `backgroundWork`. A reason
 * that only says the agent moved between two looks waits like a turn; one
 * this client does not know waits with no reason, and its caller says what
 * it can (`agentUpdateRefusal`). Scheduled tasks hold only a restart asked to
 * wait for them (`scheduledWorkHolds`), alone or beside other work: such an
 * agent waits for the person and isn't asked to end its work. */
export function refusedForNow(
	reasonCode: unknown,
	backgroundWork?: unknown,
	scheduledWorkHolds = false,
): AgentUpdateRowState {
	if (
		reasonCode === "agent_working" ||
		reasonCode === "agent_background_work"
	) {
		const scheduled = scheduledWork(backgroundWork);
		if (scheduledWorkHolds && (scheduled === "only" || scheduled === "beside"))
			return waiting("scheduled_tasks");
		if (scheduled === "unknown") return waiting("scheduled_beside_unknown");
	}
	if (reasonCode === "agent_observation_changed")
		return waiting("agent_working");
	return typeof reasonCode === "string" && WAIT_REASONS.has(reasonCode)
		? waiting(reasonCode as AgentUpdateWaitReason)
		: { kind: "waiting", reason: null, message: "" };
}

/** Background work alone holds the agent: its own turn is over, and it was
 * not asked to end that work. */
export function waitsForBackgroundWork(state: AgentUpdateRowState): boolean {
	return state.kind === "waiting" && state.reason === "agent_background_work";
}

/** Background work holds the agent, whether or not Dure already asked it to
 * wrap up: its foreground turn is over, so an explicit restart over
 * background work can unblock it. */
export function waitsForBackgroundWorkOrAsked(
	state: AgentUpdateRowState,
): boolean {
	return (
		state.kind === "waiting" &&
		(state.reason === "agent_background_work" ||
			state.reason === "asked_to_finish")
	);
}

/** A row the run still has to take. */
export function isPending(state: AgentUpdateRowState): boolean {
	return state.kind === "ready" || state.kind === "waiting";
}

/** A row the run stops at until it is resolved. */
export function holdsRun(state: AgentUpdateRowState): boolean {
	return state.kind === "start_failed" || state.kind === "checking";
}

/** The release changed. Only the terminal the backend started can say
 * whether the conversation is waiting for the person to resume it. */
export function updatedRuntime(
	runtime: Extract<DureAgentRuntimeProjectionInspectResultV1, { state: "stable" }>,
): Extract<AgentUpdateRowState, { kind: "updated" }> {
	if (
		runtime.interactionProfile !== "native_cli" ||
		!runtime.providerConversationRef
	)
		return { kind: "updated" };
	return {
		kind: "updated",
		resumed: {
			sessionId: runtime.sessionId,
			terminalEpoch: runtime.stopFence.terminalEpoch,
		},
	};
}

/** A dialog can appear after the backend committed the restart. A silent
 * start can also wait for input without reporting which dialog it shows.
 * Exclude later turns, a task's own questions and unsent drafts. */
export function resumeWaitsForAnswer(
	{ agentId, state }: { agentId: string; state: AgentUpdateRowState },
	agents: readonly Pick<Agent, "id" | "sessionId">[],
	runtimes: Readonly<Record<string, HmuxAgentRuntimeState>>,
): boolean {
	if (state.kind !== "updated" || !state.resumed) return false;
	const { resumed } = state;
	const runtime = runtimes[resumed.sessionId];
	return (
		runtime?.terminalEpoch === resumed.terminalEpoch &&
		runtime.lifecycle === "running" &&
		runtime.turnCompletedCount === "0" &&
		runtime.attention === "input_required" &&
		!runtime.questionRequest &&
		(waitsInTerminal(hostWaitOf(runtime)) ||
			(!runtime.inputReason && runtime.source === "process_lifecycle") ||
			!!runtime.startupGate) &&
		agents.some((agent) => agent.id === agentId && agent.sessionId === resumed.sessionId)
	);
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
				: updatedRuntime(observed);
		case "dormant":
			return { kind: "start_failed", cause: null };
		case "repair_required": {
			const check = agentRuntimeFailureCheck(observed);
			return {
				kind: "start_failed",
				cause: agentRuntimeFailureCause(observed.failureKind),
				...(check && {
					check,
					account: accountOf(observed.targetExecutionProfile),
				}),
			};
		}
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
	if (state.kind === "updated") return !!state.waitingForAnswer;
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
	let updated = 0;
	let waiting = 0;
	let waitingForYou = 0;
	for (const state of states) {
		if (waitsForPerson(state)) waitingForYou++;
		else if (state.kind === "updated") updated++;
		else if (state.kind === "waiting") waiting++;
	}
	return { total: states.length, updated, waiting, waitingForYou };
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
	return agentUpdateCounts(states).updated === states.length ? "done" : "left";
}
