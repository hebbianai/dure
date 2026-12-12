// The main window's Host observations, held by every other window.
//
// Every window resolves its own display state, but only the main window
// observes the Host (#820, #819). Every other window holds what it vouches for
// as its own observations.

import {
	createMirroredAgentRuntimeObservations,
	type MirroredAgentRuntime,
	mirroredAgentRuntime,
	sameMirroredAgentRuntime,
} from "@/lib/sessions/runtime/mirroredAgentRuntime";
import {
	isRuntimeSample,
	validIdentifier,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { createMainWindowMirror } from "@/lib/workspace/window/mainWindowMirror";
import { useStore } from "@/store";

type Store = ReturnType<typeof useStore.getState>;

function vouchedInputsChanged(state: Store, previous: Store): boolean {
	return (
		state.agents !== previous.agents ||
		state.agentActivity !== previous.agentActivity ||
		state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState ||
		state.sessionAgentRuntimeObservers !== previous.sessionAgentRuntimeObservers
	);
}

function parseMirroredAgentRuntime(
	payload: unknown,
): MirroredAgentRuntime | undefined {
	if (!payload || typeof payload !== "object") return undefined;
	const { observed, exitedAgentIds } = payload as Record<string, unknown>;
	if (
		!Array.isArray(observed) ||
		!observed.every(isRuntimeSample) ||
		!Array.isArray(exitedAgentIds) ||
		!exitedAgentIds.every((agentId) => validIdentifier(agentId))
	) {
		return undefined;
	}
	return { observed, exitedAgentIds };
}

export const agentRuntimeWindowMirror =
	createMainWindowMirror<MirroredAgentRuntime>({
		event: "dure://agent-session/mirrored-runtime",
		read: () => mirroredAgentRuntime(useStore.getState()),
		subscribe: (onChange) =>
			useStore.subscribe((state, previous) => {
				if (vouchedInputsChanged(state, previous)) onChange();
			}),
		same: sameMirroredAgentRuntime,
		vouches: ({ observed, exitedAgentIds }) =>
			observed.length > 0 || exitedAgentIds.length > 0,
		// The exits it recorded stay exits.
		withdrawn: ({ exitedAgentIds }) => ({ observed: [], exitedAgentIds }),
		parse: parseMirroredAgentRuntime,
		hold: () =>
			createMirroredAgentRuntimeObservations({
				begin: (sessionId) =>
					useStore.getState().beginSessionAgentRuntimeObservation(sessionId),
				recordExit: (agentId) =>
					useStore.getState().setAgentActivity(agentId, "exited"),
			}),
	});
