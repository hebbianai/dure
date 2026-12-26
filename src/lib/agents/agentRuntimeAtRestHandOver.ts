// Changes this app kept for a backend-run agent before the agent's backend
// kept them itself (#3902): a model, effort or account for the agent's next
// rest (a `pendingCredentialSwitch` with a selection revision) and a move
// into Chat (`pendingChatHandover`). Each agent's are handed to its backend
// in one request and deleted here once that backend has answered, or once
// the agent has a change its backend keeps: that one was asked for later.
// This file and the saved fields go in 0.3.72.

import {
	type AgentWaitingChangeEdit,
	backendWaitsForRest,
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
/** How long it leaves that backend before it asks again: one that restarts
 * for the update answers nothing for a while. */
const RETRY_GAP_MS = 30_000;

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
 * nothing stays saved here. A backend that gave no answer, or of which this
 * window can't tell yet that it keeps changes, is asked again after a
 * while, a few times a run, and at the next start. */
export function installSavedChangeHandOver(
	ask: typeof askBackend = askBackend,
	keeps: (
		profileId: string | undefined,
	) => Promise<boolean> = backendWaitsForRest,
): () => void {
	const tried = new Map<
		string,
		{ count: number; atMs: number; asking: boolean }
	>();
	const retries = new Set<ReturnType<typeof setTimeout>>();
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
		const nowMs = Date.now();
		const nothingToAsk = new Set<string>();
		for (const agent of state.agents) {
			const saved = savedChangeForBackend(agent, nowMs);
			if (!saved) continue;
			const key = keyOf(agent, state.projects);
			// A change its backend keeps was asked for after the saved one,
			// which showed nowhere meanwhile: the later one stays as it is.
			if (
				agent.atRest !== undefined ||
				!waitingChangeAsks(waitingChangeRequest(undefined, saved.edit))
			) {
				nothingToAsk.add(key);
				continue;
			}
			const last = tried.get(key);
			if (
				!state.sessionAgentRuntimeState[agent.sessionId] ||
				last?.asking ||
				(last &&
					(last.count >= TRIES || nowMs - last.atMs < RETRY_GAP_MS))
			) {
				continue;
			}
			const backendProfileId = agentTargetBackendProfileId(
				agent,
				state.projects,
			);
			const attempt = {
				count: (last?.count ?? 0) + 1,
				atMs: nowMs,
				asking: true,
			};
			tried.set(key, attempt);
			// A backend that keeps no change answers a working agent with its
			// busy refusal. Where this window can't tell that it keeps them,
			// that refusal would decide nothing, so it is not asked yet.
			void keeps(backendProfileId)
				.then((kept) =>
					kept
						? ask({
								agentId: agent.id,
								...(backendProfileId !== undefined && { backendProfileId }),
								...saved,
							}).then(() => true, answered)
						: false,
				)
				.catch(() => false)
				.then((decided) => {
					attempt.asking = false;
					if (decided) return forget(new Set([key]));
					if (disposed || attempt.count >= TRIES) return;
					const retry = setTimeout(() => {
						retries.delete(retry);
						handOver();
					}, RETRY_GAP_MS);
					retries.add(retry);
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
		for (const retry of retries) clearTimeout(retry);
		retries.clear();
	};
}
