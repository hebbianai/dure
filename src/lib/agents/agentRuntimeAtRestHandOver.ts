// Changes this app kept for a backend-run agent before the agent's backend
// kept them itself (#3902): a model, effort or account for the agent's next
// rest (a `pendingCredentialSwitch` with a selection revision) and a move
// into Chat (`pendingChatHandover`). Each agent's are handed to its backend
// once, in one request, and deleted here. This file and the saved fields go
// in 0.3.72.

import type { AgentWaitingChangeEdit } from "@/lib/agents/agentRuntimeAtRest";
import { savedForBackend } from "@/lib/sessions/credentials/deferredCredentialSwitch";
import { useStore } from "@/store";
import type { Agent } from "@/types";

type Saved = Pick<Agent, "pendingCredentialSwitch" | "pendingChatHandover">;

export interface SavedChange {
	readonly edit: AgentWaitingChangeEdit;
	readonly shareConversations?: true;
}

/** What `agent`'s backend is asked to keep for it: none when this app saved
 * nothing for a backend. */
export function savedChangeForBackend(agent: Saved): SavedChange | undefined {
	const kept = agent.pendingCredentialSwitch;
	const intent = kept && savedForBackend(kept) ? kept : undefined;
	const chat = agent.pendingChatHandover !== undefined;
	if (!intent && !chat) return undefined;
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
			...(chat && { chat: true as const }),
		},
		...(intent?.shareConversations && { shareConversations: true as const }),
	};
}

function forget(agentId: string): void {
	useStore.setState((state) => ({
		agents: state.agents.map((agent) => {
			if (agent.id !== agentId || !savedChangeForBackend(agent)) return agent;
			const kept = agent.pendingCredentialSwitch;
			return {
				...agent,
				...(kept && savedForBackend(kept) && { pendingCredentialSwitch: undefined }),
				pendingChatHandover: undefined,
			};
		}),
	}));
}

async function askBackend(
	request: SavedChange & { agentId: string },
): Promise<unknown> {
	const { transitionAgentRuntimeAtRest } = await import(
		"@/lib/agents/agentRuntimeTransitionAction"
	);
	return transitionAgentRuntimeAtRest(request);
}

/** Main-window-only service. An agent's saved changes are handed over when
 * its runtime is known, so its backend is there to ask, and once per run.
 * Whatever the backend answers, nothing stays saved here: what it keeps shows
 * as its own change, and what it refuses does not wait. */
export function installSavedChangeHandOver(
	ask: typeof askBackend = askBackend,
): () => void {
	const asked = new Set<string>();
	let disposed = false;
	const handOver = () => {
		if (disposed) return;
		const state = useStore.getState();
		for (const agent of state.agents) {
			const saved = savedChangeForBackend(agent);
			if (
				!saved ||
				asked.has(agent.id) ||
				!state.sessionAgentRuntimeState[agent.sessionId]
			) {
				continue;
			}
			asked.add(agent.id);
			void ask({ agentId: agent.id, ...saved })
				.catch(() => undefined)
				.finally(() => forget(agent.id));
		}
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
