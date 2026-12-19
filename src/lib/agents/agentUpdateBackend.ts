import {
	type AgentUpdateRowState,
	refusedForNow,
	restingState,
} from "@/lib/agents/agentUpdate";
import type { AgentUpdateDependencies } from "@/lib/agents/agentUpdateRun";
import { agentRuntimeTransitionRoute } from "@/lib/agents/agentRuntimeProfileSwitch";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { t } from "@/lib/i18n";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import {
	createDureAgentRuntimeClient,
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeProjectionInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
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
function follow(agentId: string, runtime: StableRuntime): AgentUpdateRowState {
	try {
		projectAgentRuntimeTransition(agentId, runtime);
	} catch (error) {
		console.warn("[agent update] projection deferred", { agentId, error });
	}
	return { kind: "updated" };
}

const cannotRestart = (): AgentUpdateRowState => ({
	kind: "refused",
	message: t("agents.update.cannotRestart"),
});

/** The stop was recorded and the backend refused the start after it. */
const startRefused = (): AgentUpdateRowState => ({
	kind: "start_failed",
	message: t("agents.update.startRefused"),
});

/** One guarded restart: the backend refuses an agent that is not resting,
 * with the reason, and otherwise stops it and starts the same conversation on
 * the installed build. */
async function update(agentId: string): Promise<AgentUpdateRowState> {
	const client = runtimeClient(agentId);
	if (!client) return cannotRestart();
	const source = await client.inspect(agentId);
	if (source.state === "transitioning") {
		return { kind: "waiting", reason: null, message: t("agents.update.changing") };
	}
	if (source.state !== "stable" || source.interactionProfile !== "native_cli") {
		return cannotRestart();
	}
	try {
		const result = await client.hibernate({
			agentId,
			expectedSourceRevision: source.selectionRevision,
			routeAuthority: source.routeAuthority,
			wakeAfterStop: true,
		});
		return result.state === "stable" ? follow(agentId, result) : startRefused();
	} catch (error) {
		if (error instanceof DureAgentRuntimeSourceActiveError) {
			const details = error.requestError.details;
			return refusedForNow(
				details?.reasonCode,
				error.requestError.message,
				details?.backgroundWork,
			);
		}
		if (dureBackendRefused(error, "agent_runtime_target_deferred")) {
			return startRefused();
		}
		throw error;
	}
}

/** Wake an agent whose stop was recorded and whose start failed. */
async function startAgain(agentId: string): Promise<AgentUpdateRowState> {
	const client = runtimeClient(agentId);
	if (!client) return cannotRestart();
	const source = await client.inspect(agentId);
	if (source.state === "stable") return { kind: "updated" };
	const woken =
		await wakeManagedRuntime<DureAgentRuntimeProjectionInspectResultV1>(
			source,
			{ wake: (dormant) => client.wake(dormant) },
		);
	return follow(agentId, woken);
}

function host(agentId: string) {
	const state = useStore.getState();
	const sessionId = state.agents.find(
		(agent) => agent.id === agentId,
	)?.sessionId;
	const runtime =
		sessionId === undefined
			? undefined
			: state.sessionAgentRuntimeState[sessionId];
	return { revision: runtime?.revision, resting: restingState(runtime) };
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
		if (next.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState) {
			wake();
		}
	});
}

export const agentUpdateBackend: AgentUpdateDependencies = {
	update,
	startAgain,
	host,
	focused,
	watchHosts,
	now: Date.now,
};
