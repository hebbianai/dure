import { useCallback, useSyncExternalStore } from "react";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import {
	applyWaitingChangeNow,
	removeFromWaitingChange,
	type WaitingChangeTarget,
} from "@/lib/agents/agentRuntimeAtRestActions";
import type {
	ChatMoveOutcome,
	NativeAgentViewPort,
	NativeAgentViewV1,
	WaitingChatMove,
} from "@/lib/agents/chatHandover";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The pane's View port: every move runs in this window. */
export function localNativeAgentViewPort(
	target: WaitingChangeTarget,
): NativeAgentViewPort {
	return {
		setView: async (view) => setNativeAgentView(target.agentId, view),
		requestChat: () => requestChatHandover(target),
		applyChatNow: () => applyChatHandoverNow(target),
		cancelChat: async () => {
			await removeFromWaitingChange(target, "chat");
		},
	};
}

/** The move into Chat that waits for the agent's rest, or the one that ended
 * without applying and still shows why. `scheduledOnly`: its Host reports
 * nothing but prompts scheduled for later, which hold the move and only it,
 * and which a move made now ends, also after one that ended. */
export function waitingChatMove(
	agent: Pick<Agent, "atRest"> | undefined,
	scheduledOnly = false,
): WaitingChatMove | undefined {
	const change = agentWaitingChange(agent);
	if (!change?.chat) return undefined;
	return {
		...(change.cause !== undefined ? { cause: change.cause } : {}),
		...(scheduledOnly ? { scheduled: true as const } : {}),
	};
}

/** The same for a View control, which reads the agent's Host state too. */
export function useWaitingChatMove(agent: Agent): WaitingChatMove | undefined {
	const scheduledOnly = useStore(
		(state) =>
			state.sessionAgentRuntimeState[agent.sessionId]?.scheduledOnly === true,
	);
	return waitingChatMove(agent, scheduledOnly);
}

/** The pane's last observer view, remembered per Agent across remounts and
 * restarts. Moving into Chat starts the next Terminal on the terminal itself. */
export function setNativeAgentView(
	agentId: string,
	view: NativeAgentViewV1,
): void {
	useStore.setState((state) => ({
		agents: state.agents.map((agent) =>
			agent.id !== agentId || agent.nativeView === view
				? agent
				: { ...agent, nativeView: view },
		),
	}));
}

// --- In-flight presentation ------------------------------------------------

const inFlight = new Set<string>();
const listeners = new Set<() => void>();

function setInFlight(agentId: string, active: boolean): void {
	if (active === inFlight.has(agentId)) return;
	if (active) inFlight.add(agentId);
	else inFlight.delete(agentId);
	for (const listener of listeners) listener();
}

/** True while this window asks for a Terminal → Chat move of this Agent. The
 * move a backend applies at the Agent's rest shows in the Agent's runtime. */
export function useChatHandoverInFlight(agentId: string): boolean {
	const subscribe = useCallback((listener: () => void) => {
		listeners.add(listener);
		return () => listeners.delete(listener);
	}, []);
	return useSyncExternalStore(
		subscribe,
		() => inFlight.has(agentId),
		() => false,
	);
}

async function runExclusive<T>(
	agentId: string,
	run: () => Promise<T>,
): Promise<T> {
	if (inFlight.has(agentId)) throw new Error("chat_handover_in_progress");
	setInFlight(agentId, true);
	try {
		return await run();
	} finally {
		setInFlight(agentId, false);
	}
}

/** Chat is the primary move. A Terminal at rest moves now; a busy one keeps
 * working, and its backend keeps the move for its rest with whatever else
 * waits (#3902). Nothing is discarded. A backend that keeps no move refuses
 * a working agent's: that is the answer `busy`, and nothing waits. */
export function requestChatHandover(
	target: WaitingChangeTarget,
): Promise<ChatMoveOutcome> {
	return runExclusive(target.agentId, async () => {
		const { transitionAgentRuntimeAtRest } = await import(
			"@/lib/agents/agentRuntimeTransitionAction"
		);
		try {
			const outcome = await transitionAgentRuntimeAtRest({
				...target,
				edit: { chat: true },
			});
			return outcome.kind === "waits" ? "scheduled" : "completed";
		} catch (error) {
			if (error instanceof DureAgentRuntimeSourceActiveError && error.waitable) {
				return "busy";
			}
			throw error;
		}
	});
}

/** The explicit secondary choice: stop the current turn and move now, with
 * everything else that waits. The caller has confirmed the discard. A move
 * that ended without applying is asked for anew. */
export function applyChatHandoverNow(
	target: WaitingChangeTarget,
): Promise<void> {
	return runExclusive(target.agentId, () =>
		applyWaitingChangeNow(target, { chat: true }),
	);
}
