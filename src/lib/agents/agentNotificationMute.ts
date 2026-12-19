import { useStore } from "@/store";
import type { Agent } from "@/types";

/**
 * Whether the person muted this agent's notifications.
 *
 * The flag silences alerts only: the desktop notification and the phone
 * push are both skipped by the notifier, and a paired phone reads it from the
 * catalog for its own local alerts. Attention is untouched, so a muted agent
 * still reaches Next up, Needs you and its unread dot.
 */
export function agentNotificationsMuted(
	agent: Pick<Agent, "notificationsMuted">,
): boolean {
	return agent.notificationsMuted === true;
}

/** An agent's mute as this app records it: what the person sees, and what the
 * agent's backend holds as far as this app knows (`Agent.muteHeld`). */
export interface AgentMute {
	readonly muted: boolean;
	readonly held: boolean | undefined;
}

export function agentMute(
	agent: Pick<Agent, "notificationsMuted" | "muteHeld">,
): AgentMute {
	return { muted: agentNotificationsMuted(agent), held: agent.muteHeld };
}

/** What the agent's backend has yet to hear: the person's `change`, or a mute
 * this app `kept` from before backends held any. */
export function agentMuteToSend({
	muted,
	held,
}: AgentMute): "change" | "kept" | undefined {
	if (held === undefined) return muted ? "kept" : undefined;
	return muted === held ? undefined : "change";
}

/** The person mutes or unmutes one agent. `agentMuteSync` tells its backend. */
export function setAgentNotificationsMuted(
	agentId: string,
	muted: boolean,
): void {
	updateAgentMutes([agentId], (_id, now) =>
		// Where the backend has said nothing yet, the choice still is a change.
		now.muted === muted ? now : { muted, held: now.held ?? now.muted },
	);
}

/** Records what the agents' backend answered to a question about them. `held` is
 * what it holds, by agent; one it does not name it holds nothing of. `asked` is
 * each mute as it was when the question went out: where the person has changed
 * it since, their choice stays, and goes out next. */
export function recordHeldMutes(
	asked: ReadonlyMap<string, AgentMute>,
	held: ReadonlyMap<string, boolean>,
): void {
	updateAgentMutes([...asked.keys()], (id, now) => {
		const answer = held.get(id);
		const before = asked.get(id);
		const untouched = now.muted === before?.muted && now.held === before.held;
		return {
			muted: (untouched ? answer : undefined) ?? now.muted,
			held: answer,
		};
	});
}

/** An unmuted agent carries no flag at all. */
function updateAgentMutes(
	agentIds: readonly string[],
	update: (agentId: string, now: AgentMute) => AgentMute,
): void {
	const named = new Set(agentIds);
	useStore.setState((state) => {
		let changed = false;
		const agents = state.agents.map((agent) => {
			if (!named.has(agent.id)) return agent;
			const now = agentMute(agent);
			const next = update(agent.id, now);
			if (next.muted === now.muted && next.held === now.held) return agent;
			changed = true;
			const { notificationsMuted: _muted, muteHeld: _held, ...rest } = agent;
			return {
				...rest,
				...(next.muted && { notificationsMuted: true as const }),
				...(next.held !== undefined && { muteHeld: next.held }),
			};
		});
		return changed ? { agents } : state;
	});
}

/** The menus' view of one agent's mute: undefined for a row with no agent. */
export function useAgentNotificationsMute(agentId: string | undefined): {
	muted: boolean | undefined;
	toggle: () => void;
} {
	const muted = useStore((state) => {
		const agent =
			agentId === undefined
				? undefined
				: state.agents.find((candidate) => candidate.id === agentId);
		return agent ? agentNotificationsMuted(agent) : undefined;
	});
	return {
		muted,
		toggle: () => {
			if (agentId !== undefined && muted !== undefined) {
				setAgentNotificationsMuted(agentId, !muted);
			}
		},
	};
}
