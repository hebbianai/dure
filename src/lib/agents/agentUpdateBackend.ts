import {
	type AgentUpdateCandidate,
	type AgentUpdateRowState,
	afterRestart,
	queuedChange,
	refusedForNow,
	restingState,
} from "@/lib/agents/agentUpdate";
import type { AgentUpdateAsk } from "@/lib/agents/agentUpdateAsk";
import type {
	AgentUpdateDependencies,
	AgentUpdateMessageOutcome,
	AgentUpdateRow,
} from "@/lib/agents/agentUpdateRun";
import { agentRuntimeTransitionRoute } from "@/lib/agents/agentRuntimeProfileSwitch";
import { agentRuntimeRepair } from "@/lib/agents/agentRuntimeRepair";
import { structuredAgentTierInputs } from "@/lib/agents/structuredAgentRuntime";
import { agentUpdateRefusal } from "@/lib/agents/agentUpdateRefusal";
import { agentRestartText } from "@/lib/agents/agentUpdateText";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { resumeAgentRuntimeRepair } from "@/lib/agents/agentRuntimeTransitionAction";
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
import { showErrorToast, showToast } from "@/lib/toast";
import { useStore } from "@/store";
import { wakeManagedRuntime } from "../../../cli/lib/managed-runtime-recovery.mjs";

type StableRuntime = Extract<
	DureAgentRuntimeProjectionInspectResultV1,
	{ state: "stable" }
>;

function runtimeClient(agentId: string) {
	const { agents, projects } = useStore.getState();
	const agent = agents.find((candidate) => candidate.id === agentId);
	const project = projects.find(
		(candidate) => candidate.id === agent?.projectId,
	);
	const route = agent && agentRuntimeTransitionRoute(agent, project);
	return route
		? createDureAgentRuntimeClient({ profileId: route.backendProfileId })
		: undefined;
}

/** The store follows the backend's committed runtime, so the pane attaches
 * to the new Host. A store that moved on in between converges by itself; the
 * agent is restarted either way. */
function follow(agentId: string, runtime: StableRuntime): void {
	try {
		projectAgentRuntimeTransition(agentId, runtime);
	} catch (error) {
		console.warn("[agent update] projection deferred", { agentId, error });
	}
}

const CANNOT_RESTART: AgentUpdateRowState = {
	kind: "start_failed",
	cause: "cannot_restart",
};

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
	const row = afterRestart(observed, sourceRevision, message);
	if (row.kind === "updated" && observed.state === "stable") {
		follow(agentId, observed);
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
	if (source.state === "transitioning") {
		return {
			kind: "waiting",
			reason: null,
			message: t("agents.update.changing"),
		};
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
		});
		if (result.state === "stable") {
			follow(agentId, result);
			return { kind: "updated" };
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

/** Start an agent the run found not running: wake a stopped one, or restart
 * a parked one as the pane's Resume does. What it reads as afterwards
 * decides the row, with the cause when it still doesn't run. */
async function startAgain(agentId: string): Promise<AgentUpdateRowState> {
	const client = runtimeClient(agentId);
	if (!client) return CANNOT_RESTART;
	const observed = await client.inspect(agentId).catch(() => undefined);
	try {
		if (observed?.state === "dormant") {
			await wakeManagedRuntime<DureAgentRuntimeProjectionInspectResultV1>(
				observed,
				{ wake: (dormant) => client.wake(dormant) },
			);
		} else if (observed?.state === "repair_required") {
			const repair = agentRuntimeRepair(observed);
			if (repair) await resumeAgentRuntimeRepair(agentId, repair);
		}
	} catch {
		// The runtime it leaves behind says why.
	}
	return check(agentId, null, "");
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
	const text = agentRestartText(row, answer);
	if (answer.kind === "updated" || answer.kind === "waiting") showToast(text);
	else showErrorToast(text);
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
