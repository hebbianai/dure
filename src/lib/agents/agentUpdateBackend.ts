import {
	type AgentUpdateCandidate,
	type AgentUpdateRowState,
	afterRestart,
	queuedChange,
	refusedForNow,
	restingState,
	updatedRuntime,
} from "@/lib/agents/agentUpdate";
import type { AgentUpdateAsk } from "@/lib/agents/agentUpdateAsk";
import type {
	AgentUpdateDependencies,
	AgentUpdateMessageOutcome,
	AgentUpdateRow,
} from "@/lib/agents/agentUpdateRun";
import { agentRuntimeTransitionRoute } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	followCommittedRuntime,
	startStoppedAgentRuntime,
} from "@/lib/agents/agentRuntimeStart";
import { recordTerminalObservation } from "@/lib/agents/terminalLaunchPresentation";
import { structuredAgentTierInputs } from "@/lib/agents/structuredAgentRuntime";
import { sayRestartAnswered } from "@/lib/agents/agentRestartToast";
import { agentUpdateRefusal } from "@/lib/agents/agentUpdateRefusal";
import { t } from "@/lib/i18n";
import {
	createDureAgentRuntimeClient,
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeProjectionInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import {
	agentInputNotWritten,
	sendHmuxAgentCommandInput,
} from "@/lib/sessions/managed/managedAgentInput";
import { ManagedAgentInputError } from "@/lib/sessions/managed/managedAgentInputError";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { useStore } from "@/store";
import type { BackgroundProcessesV1 } from "../../../cli/lib/contracts/agent-runtime.mjs";

function runtimeProfileId(agentId: string): string | undefined {
	const { agents, projects } = useStore.getState();
	const agent = agents.find((candidate) => candidate.id === agentId);
	const project = projects.find(
		(candidate) => candidate.id === agent?.projectId,
	);
	return agent && agentRuntimeTransitionRoute(agent, project)?.backendProfileId;
}

function runtimeClient(agentId: string) {
	const profileId = runtimeProfileId(agentId);
	return profileId ? createDureAgentRuntimeClient({ profileId }) : undefined;
}

const CANNOT_RESTART: AgentUpdateRowState = {
	kind: "start_failed",
	cause: "cannot_restart",
};

function applyingRestart(
	agentId: string,
	observed: DureAgentRuntimeProjectionInspectResultV1,
): AgentUpdateRowState | undefined {
	if (observed.state !== "stable") return;
	const state = useStore.getState();
	if (observed.pendingNativeRehost || state.agentRuntimeLaunchPresentation[agentId]?.pendingNativeRehost) {
		const agent = state.agents.find((one) => one.id === agentId);
		const profile = runtimeProfileId(agentId);
		if (profile) recordTerminalObservation(agent, profile, observed);
	}
	if (observed.pendingNativeRehost?.state === "applying") {
		// Only the live presentation knows when the restart line should clear.
		return { kind: "waiting", reason: null, message: "" };
	}
}

/** What the agent reads as now, when no answer says for sure: the backend's
 * runtime decides (afterRestart). One that can't be read isn't known yet. */
async function check(
	agentId: string,
	sourceRevision: number | null,
	message: string,
): Promise<AgentUpdateRowState> {
	const client = runtimeClient(agentId);
	if (!client) return CANNOT_RESTART;
	let observed: DureAgentRuntimeProjectionInspectResultV1;
	try {
		observed = await client.inspect(agentId);
	} catch {
		return { kind: "checking", sourceRevision, message };
	}
	const applying = applyingRestart(agentId, observed);
	if (applying) return applying;
	const row = afterRestart(observed, sourceRevision, message);
	if (row.kind === "updated" && observed.state === "stable") {
		followCommittedRuntime(agentId, observed);
	}
	return row;
}

/** One guarded restart: the backend refuses an agent that is not resting,
 * with the reason, and otherwise stops it and starts the same conversation on
 * the installed build. Any other answer, or none, is checked against what
 * the agent reads as after it. */
async function update({
	agentId,
	sessionId,
	scheduledWorkHolds = false,
	stopBackgroundWork = false,
	stopProcesses,
	restart,
}: AgentUpdateCandidate): Promise<AgentUpdateRowState> {
	// Moved to a new session since it was counted, as by Resume in its pane:
	// that one started on the installed build.
	const agent = useStore.getState().agents.find((one) => one.id === agentId);
	if (agent && agent.sessionId !== sessionId) return { kind: "updated" };
	const queued = queuedChange(agent);
	if (queued) return queued;
	const client = runtimeClient(agentId);
	if (!client) return CANNOT_RESTART;
	const source = await client.inspect(agentId);
	const applying = applyingRestart(agentId, source);
	if (applying) return applying;
	if (source.state === "transitioning") {
		return { kind: "waiting", reason: null, message: t("agents.update.changing") };
	}
	if (source.state !== "stable") return afterRestart(source, null, "");
	if (source.interactionProfile !== "native_cli") {
		// A Chat moves to a newer Dure by itself; only the person restarts one.
		if (!restart)
			return { kind: "refused", message: t("agents.update.cannotRestart") };
		if (source.providerConversationRef === null)
			return { kind: "refused", message: t("agents.restart.noConversation") };
	}
	try {
		const result = await client.hibernate({
			agentId,
			expectedSourceRevision: source.selectionRevision,
			routeAuthority: source.routeAuthority,
			wakeAfterStop: true,
			scheduledWorkHolds,
			...(stopBackgroundWork ? { stopBackgroundWork: true } : {}),
			// Only a backend that named some takes a list.
			...(stopBackgroundWork && stopProcesses?.length
				? { stopProcesses }
				: {}),
		});
		if (result.state === "stable") {
			const { agreedProcesses, ...runtime } = result;
			followCommittedRuntime(agentId, runtime);
			return {
				...updatedRuntime(runtime),
				...(agreedProcesses ? { agreed: agreedProcesses } : {}),
			};
		}
		return check(agentId, source.selectionRevision, "");
	} catch (error) {
		if (error instanceof DureAgentRuntimeSourceActiveError) {
			const details = error.requestError.details;
			const row = refusedForNow(
				details?.reasonCode,
				details?.backgroundWork,
				scheduledWorkHolds,
			);
			return row.kind === "waiting" && row.reason === null
				? { ...row, message: agentUpdateRefusal(agentId, error) }
				: row;
		}
		return check(
			agentId,
			source.selectionRevision,
			agentUpdateRefusal(agentId, error),
		);
	}
}

/** How long the person waits for the names before Dure asks without them. */
const PROCESSES_READ_MS = 10_000;

/** The processes "Restart anyway" stops, read before the person is asked.
 * None when there are none to name; `null` when they couldn't be read in time.
 * Either way the restart stops none, and the question says that a script may
 * still run. */
export async function agentBackgroundProcesses(
	agentId: string,
): Promise<BackgroundProcessesV1 | null> {
	let timer: ReturnType<typeof setTimeout> | undefined;
	try {
		return await Promise.race([
			runtimeClient(agentId)?.backgroundProcesses(agentId) ?? null,
			new Promise<null>((resolve) => {
				timer = setTimeout(() => resolve(null), PROCESSES_READ_MS);
			}),
		]);
	} catch {
		return null;
	} finally {
		clearTimeout(timer);
	}
}

/** Start an agent the run found not running, as every Resume of one does
 * (`startStoppedAgentRuntime`). What it reads as afterwards decides the row,
 * with the cause when it still doesn't run. */
async function startAgain(agentId: string): Promise<AgentUpdateRowState> {
	const profileId = runtimeProfileId(agentId);
	if (!profileId) return CANNOT_RESTART;
	// The runtime a failed start leaves behind says why. A start refused before
	// it began leaves the agent as it was, so its answer says why.
	let refusal = "";
	try {
		await startStoppedAgentRuntime(agentId, profileId);
	} catch (error) {
		refusal = agentUpdateRefusal(agentId, error);
	}
	const row = await check(agentId, null, "");
	return refusal && row.kind === "start_failed" && row.cause === "cannot_restart"
		? { kind: "refused", message: refusal }
		: row;
}

function host(agentId: string) {
	const state = useStore.getState();
	const agent = state.agents.find((one) => one.id === agentId);
	if (agent?.interactionProfile) {
		// A Chat has no Host: its backend's reading stands in for one.
		const chat = structuredAgentTierInputs(
			agent,
			state.structuredAgentRuntimeTiers,
			undefined,
		)?.hmux;
		return {
			revision: chat && JSON.stringify(chat),
			resting: restingState(chat, agent),
		};
	}
	const runtime =
		agent === undefined
			? undefined
			: state.sessionAgentRuntimeState[agent.sessionId];
	return {
		session: agent?.sessionId,
		revision: runtime?.revision,
		// Its hooks' start report can be lost, as under load; the program then
		// still says itself, in its status line, that it rests at its prompt.
		reported:
			runtime?.source === "provider_event" ||
			runtime?.programStatus?.state === "idle" ||
			runtime?.programStatus?.state === "done",
		resting: restingState(runtime, agent),
	};
}

const asks = () => useStore.getState().uiPrefs.agentUpdateAsks ?? {};

function setAsk(agentId: string, ask: AgentUpdateAsk | null): void {
	const { [agentId]: _, ...others } = asks();
	useStore.getState().setUiPrefs({
		agentUpdateAsks: ask ? { ...others, [agentId]: ask } : others,
	});
}

/** One guarded write, which the Host refuses at once while the prompt is the
 * person's. A write whose answer was lost may have arrived, and counts as
 * sent: no agent hears it twice. */
async function message(
	agentId: string,
	session: string,
	text: string,
): Promise<AgentUpdateMessageOutcome> {
	const agent = useStore.getState().agents.find((one) => one.id === agentId);
	if (agent?.sessionId !== session) return "not_sent";
	try {
		await sendHmuxAgentCommandInput(agent, text, true, 0);
		return "sent";
	} catch (error) {
		if (!agentInputNotWritten(error)) return "sent";
		return error instanceof ManagedAgentInputError &&
			error.code === "hmux_input_draft_pending"
			? "unsent_text"
			: "not_sent";
	}
}

function restartAnswered(
	row: AgentUpdateRow,
	answer: AgentUpdateRowState,
): void {
	// Deleted while it waited: there is nothing left to say it of.
	if (!useStore.getState().agents.some((one) => one.id === row.agentId)) return;
	sayRestartAnswered(row, answer);
}

/** Agents shown in the active pane of a Space this window has mounted. */
function focused(): ReadonlySet<string> {
	const mounted = mountedDockviewEntries();
	const active = new Set(
		mounted.flatMap(([desktopId, api]) =>
			api.activePanel ? [`${desktopId}\0${api.activePanel.id}`] : [],
		),
	);
	return new Set(
		agentPaneLocations(useStore.getState().layouts, mounted)
			.filter((pane) => active.has(`${pane.desktopId}\0${pane.panelId}`))
			.map((pane) => pane.agentId),
	);
}

function watchHosts(wake: () => void): () => void {
	return useStore.subscribe((next, previous) => {
		if (
			next.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState ||
			next.structuredAgentRuntimeTiers !== previous.structuredAgentRuntimeTiers
		) {
			wake();
		}
	});
}

/** Shorter than the waits it serves, so each comes due on time. */
const TICK_MS = 5_000;

function tick(wake: () => void): () => void {
	const timer = setMaintenanceLaneInterval(wake, TICK_MS, "agent-update");
	return () => clearMaintenanceLaneInterval(timer);
}

export const agentUpdateBackend: AgentUpdateDependencies = {
	update,
	check,
	startAgain,
	host,
	asks,
	setAsk,
	message,
	restartAnswered,
	focused,
	watchHosts,
	tick,
	now: Date.now,
};
