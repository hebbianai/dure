// The main window's Host observations, held by every other window.
//
// Every window resolves its own display state, but only the main window
// observes the Host (#820, #819). It publishes what it vouches for as that
// changes, repeats it while it vouches for anything, answers a window that
// opens later, and withdraws it as it closes. Every other window holds what
// it hears as its own observations. They end when the main window is
// destroyed, and lapse if it stalls and its repeats stop.

import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import {
	createMirroredAgentRuntimeObservations,
	type MirroredAgentRuntime,
	mirroredAgentRuntime,
	sameMirroredAgentRuntime,
} from "@/lib/sessions/runtime/mirroredAgentRuntime";
import {
	type MirroredAgentRuntimeBackend,
	publishMirroredAgentRuntime,
	subscribeMainWindowDestroyed,
	subscribeMirroredAgentRuntime,
	subscribeMirroredAgentRuntimeRequests,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { useStore } from "@/store";

/** How long a change waits for the rest of its burst, so one publication
 * carries every Host revision that arrived together. */
export const MIRRORED_AGENT_RUNTIME_COALESCE_MS = 100;
/** How often the main window repeats what it vouches for while that holds
 * anything. */
export const MIRRORED_AGENT_RUNTIME_REPEAT_MS = 10_000;
/** How long another window holds what it heard last. The maintenance lane
 * may hold a repeat up to 60 s behind interaction in the main window; the
 * observations outlive that, then lapse. */
export const MIRRORED_AGENT_RUNTIME_FRESHNESS_MS = 90_000;

type Store = ReturnType<typeof useStore.getState>;

function vouchedInputsChanged(state: Store, previous: Store): boolean {
	return (
		state.agents !== previous.agents ||
		state.agentActivity !== previous.agentActivity ||
		state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState ||
		state.sessionAgentRuntimeObservers !== previous.sessionAgentRuntimeObservers
	);
}

/** The installed publisher's withdrawal, if this is the main window. */
let installedWithdrawal: (() => Promise<void>) | undefined;

/** As the main window closes, tells every other window it vouches for no
 * state any more; the exits it recorded stay. A close that fails publishes
 * again on the next change or repeat. Nothing outside the main window. */
export function withdrawAgentRuntimeFromWindows(): Promise<void> {
	return installedWithdrawal?.() ?? Promise.resolve();
}

/** The main window's side: publishes what it vouches for to every window. */
export function publishAgentRuntimeToWindows(
	transport?: MirroredAgentRuntimeBackend,
): () => void {
	let published: MirroredAgentRuntime | undefined;
	let pending: ReturnType<typeof setTimeout> | undefined;
	const send = (runtime: MirroredAgentRuntime) => {
		globalThis.clearTimeout(pending);
		pending = undefined;
		published = runtime;
		return publishMirroredAgentRuntime(runtime, transport).catch(() => {});
	};
	const publish = () => void send(mirroredAgentRuntime(useStore.getState()));
	const schedule = () => {
		pending ??= globalThis.setTimeout(
			publish,
			MIRRORED_AGENT_RUNTIME_COALESCE_MS,
		);
	};
	const withdraw = () =>
		send({
			observed: [],
			exitedAgentIds: mirroredAgentRuntime(useStore.getState()).exitedAgentIds,
		});
	const onPageHide = () => void withdraw();
	const unsubscribe = useStore.subscribe((state, previous) => {
		if (!vouchedInputsChanged(state, previous)) return;
		if (
			published &&
			sameMirroredAgentRuntime(published, mirroredAgentRuntime(state))
		) {
			return;
		}
		schedule();
	});
	const stopAnswering = subscribeMirroredAgentRuntimeRequests(
		schedule,
		transport,
	);
	const repeat = setMaintenanceLaneInterval(
		() => {
			const current = mirroredAgentRuntime(useStore.getState());
			if (current.observed.length || current.exitedAgentIds.length) {
				schedule();
			}
		},
		MIRRORED_AGENT_RUNTIME_REPEAT_MS,
		"agent-runtime-window-mirror",
	);
	installedWithdrawal = withdraw;
	window.addEventListener("pagehide", onPageHide);
	// Windows already open hear from a main window that (re)started.
	schedule();
	return () => {
		unsubscribe();
		stopAnswering();
		clearMaintenanceLaneInterval(repeat);
		window.removeEventListener("pagehide", onPageHide);
		if (installedWithdrawal === withdraw) installedWithdrawal = undefined;
		void withdraw();
	};
}

/** Every other window's side: holds what the main window vouches for. */
export function followMainWindowAgentRuntime(
	transport?: MirroredAgentRuntimeBackend,
): () => void {
	const observations = createMirroredAgentRuntimeObservations({
		begin: (sessionId) =>
			useStore.getState().beginSessionAgentRuntimeObservation(sessionId),
		recordExit: (agentId) =>
			useStore.getState().setAgentActivity(agentId, "exited"),
		freshnessMs: MIRRORED_AGENT_RUNTIME_FRESHNESS_MS,
	});
	const stopRuntime = subscribeMirroredAgentRuntime(
		observations.apply,
		transport,
	);
	// A main window that closed without its withdrawal arriving vouches for
	// nothing from that moment.
	const stopMainDestroyed = subscribeMainWindowDestroyed(
		observations.releaseAll,
		transport,
	);
	return () => {
		stopRuntime();
		stopMainDestroyed();
		observations.releaseAll();
	};
}
