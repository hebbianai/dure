// Changes this app kept for a backend-run agent before the agent's backend
// kept them itself (#3902): a model, effort or account for the agent's next
// rest (a `pendingCredentialSwitch` with a selection revision) and a move
// into Chat (`pendingChatHandover`). Each agent's are handed to its backend
// in one request and deleted here once that backend has answered. This file
// and the saved fields go in 0.3.72.

import {
	type AgentWaitingChangeEdit,
	waitingChangeAsks,
	waitingChangeRequest,
} from "@/lib/agents/agentRuntimeAtRest";
import { agentTargetBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	DureAgentRuntimeChangeInProgress,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import {
	DureBackendRequestError,
	dureBackendRefusedForGood,
} from "@/lib/ipc/dureBackend";
import { savedForBackend } from "@/lib/sessions/credentials/deferredCredentialSwitch";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

type Saved = Pick<Agent, "pendingCredentialSwitch" | "pendingChatHandover">;

export interface SavedChange {
	readonly edit: AgentWaitingChangeEdit;
	readonly shareConversations?: true;
}

/** As long as a backend keeps a change before it ends it unapplied. */
const MAX_WAIT_MS = 24 * 60 * 60_000;
/** How often one run asks a backend that gave no answer. */
const TRIES = 3;

/** What `agent`'s backend is asked to keep for it: none when this app saved
 * nothing for a backend. A part that had ended with an error, or was asked
 * for longer ago than a backend would keep it, is not asked for again: a
 * change saved with only such parts asks for nothing. */
export function savedChangeForBackend(
	agent: Saved,
	nowMs: number,
): SavedChange | undefined {
	const kept = agent.pendingCredentialSwitch;
	const saved = kept && savedForBackend(kept) ? kept : undefined;
	const move = agent.pendingChatHandover;
	if (!saved && !move) return undefined;
	const waits = <T extends { requestedAtMs: number; lastError?: string }>(
		part: T | undefined,
	) =>
		part?.lastError === undefined &&
		part !== undefined &&
		nowMs - part.requestedAtMs < MAX_WAIT_MS
			? part
			: undefined;
	const intent = waits(saved);
	const launch = intent?.targetLaunchSelection;
	return {
		edit: {
			...(intent &&
				intent.targetCredentialId !== intent.sourceCredentialId && {
					account: { id: intent.targetCredentialId },
				}),
			...(launch && {
				settings: (base) => ({
					...base,
					model: launch.model,
					effort: launch.effort,
				}),
			}),
			...(waits(move) && { chat: true as const }),
		},
		...(intent?.shareConversations && { shareConversations: true as const }),
	};
}

/** Whether `error` is the answer of the agent's backend: it says that the
 * agent is busy and keeps no change, or refuses the change for good. An
 * error that is not its answer decides nothing: it could not be reached or
 * was restarting, the agent was changing, or this window could not ask. */
function answered(error: unknown): boolean {
	if (error instanceof DureAgentRuntimeSourceActiveError) return true;
	return (
		error instanceof DureBackendRequestError &&
		!(error instanceof DureAgentRuntimeChangeInProgress) &&
		dureBackendRefusedForGood(error)
	);
}

/** Two computers' agents can share an ID. */
function keyOf(agent: Agent, projects: readonly Project[]): string {
	return JSON.stringify([
		agentTargetBackendProfileId(agent, projects) ?? null,
		agent.id,
	]);
}

async function askBackend(
	request: SavedChange & { agentId: string; backendProfileId?: string },
): Promise<unknown> {
	const { transitionAgentRuntimeAtRest } = await import(
		"@/lib/agents/agentRuntimeTransitionAction"
	);
	return transitionAgentRuntimeAtRest(request);
}

/** Main-window-only service. An agent's saved changes are handed over when
 * its Host reports, so its backend is there to ask. What the backend keeps
 * shows as its own change, and what it refuses does not wait: either way
 * nothing stays saved here. A backend that gave no answer is asked again
 * when the agent's Host next reports, a few times a run, and at the next
 * start. */
export function installSavedChangeHandOver(
	ask: typeof askBackend = askBackend,
	now: () => number = Date.now,
): () => void {
	const tried = new Map<
		string,
		{ count: number; at: unknown; asking: boolean }
	>();
	let disposed = false;
	const forget = (done: ReadonlySet<string>) => {
		if (done.size === 0) return;
		useStore.setState((state) => ({
			agents: state.agents.map((agent) => {
				if (!done.has(keyOf(agent, state.projects))) return agent;
				const kept = agent.pendingCredentialSwitch;
				return {
					...agent,
					...(kept &&
						savedForBackend(kept) && { pendingCredentialSwitch: undefined }),
					pendingChatHandover: undefined,
				};
			}),
		}));
	};
	const handOver = () => {
		if (disposed) return;
		const state = useStore.getState();
		const nothingToAsk = new Set<string>();
		for (const agent of state.agents) {
			const saved = savedChangeForBackend(agent, now());
			if (!saved) continue;
			const key = keyOf(agent, state.projects);
			if (!waitingChangeAsks(waitingChangeRequest(undefined, saved.edit))) {
				nothingToAsk.add(key);
				continue;
			}
			const backendProfileId = agentTargetBackendProfileId(
				agent,
				state.projects,
			);
			const runtime = state.sessionAgentRuntimeState[agent.sessionId];
			const last = tried.get(key);
			if (
				!runtime ||
				last?.asking ||
				(last && (last.count >= TRIES || last.at === runtime))
			) {
				continue;
			}
			const attempt = { count: (last?.count ?? 0) + 1, at: runtime, asking: true };
			tried.set(key, attempt);
			void ask({
				agentId: agent.id,
				...(backendProfileId !== undefined && { backendProfileId }),
				...saved,
			})
				.then(() => true, answered)
				.then((decided) => {
					attempt.asking = false;
					if (decided) forget(new Set([key]));
				});
		}
		forget(nothingToAsk);
	};
	const unsubscribe = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState
		) {
			handOver();
		}
	});
	handOver();
	return () => {
		disposed = true;
		unsubscribe();
	};
}
