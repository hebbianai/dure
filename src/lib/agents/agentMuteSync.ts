// The person's mutes (#2247) between this app and each Agent's backend, which
// holds them for every computer and phone. An Agent's record says what the person
// sees and what its backend last said it holds (`Agent.muteHeld`). While the two
// differ there is something to tell the backend, so a change made while it was
// away goes out once it is back, also after a restart.
//
// A mute this app kept from before backends held any goes out once, as an
// initial one: the backend takes it only where nobody has set one there. Where a
// backend predates mutes, its Agents keep this app's.
import {
	type AgentChangeListener,
	agentManagerBackendProfileId,
	watchAgentChanges,
} from "@/lib/agents/agentChangeWatch";
import {
	type AgentMute,
	agentMute,
	agentMuteToSend,
	recordHeldMutes,
} from "@/lib/agents/agentNotificationMute";
import {
	AGENT_MUTE_BATCH,
	agentMuteRefused,
	agentMuteUnsupported,
	readAgentMutes,
	setAgentMute,
	subscribeDureAgentMuteChanges,
} from "@/lib/ipc/dureAgentMute";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How long a backend rests after a request to it failed. */
export const MUTE_RETRY_MS = 60_000;

/** The backends. Injected so a test runs without Tauri. */
export interface AgentMuteBackends {
	read: typeof readAgentMutes;
	set: typeof setAgentMute;
	/** Follows each backend's feed; returns the stop. */
	watch(listener: AgentChangeListener): () => void;
}

const BACKENDS: AgentMuteBackends = {
	read: readAgentMutes,
	set: setAgentMute,
	watch: (listener) =>
		watchAgentChanges(subscribeDureAgentMuteChanges, listener),
};

/** Keeps this app's mutes and each Agent's backend in step. One window does. */
export function installAgentMuteSync(
	backends: AgentMuteBackends = BACKENDS,
): () => void {
	let disposed = false;
	/** The Agents read since their backend last announced a change. */
	const answered = new Set<string>();
	/** Agents their backend does not know: it takes no mute of them. */
	const refused = new Set<string>();
	/** Backends that predate mutes, until their feed opens. */
	const unsupported = new Set<string>();
	/** Backends that did not answer, until the next retry or their feed speaks. */
	const resting = new Set<string>();
	/** The questions on their way, by the Agent told of or the backend read:
	 * each Agent asked about, with its mute as it was then. */
	const open = new Map<string, Map<string, AgentMute>>();

	const agentsOf = (profileId: string) =>
		useStore
			.getState()
			.agents.filter(
				(agent) => agentManagerBackendProfileId(agent) === profileId,
			);

	/** Asks `profileId` about `agents`, one question at a time under `key`,
	 * records what it holds of them and looks for what is left to do. */
	const ask = async (
		key: string,
		profileId: string,
		agents: readonly Agent[],
		question: () => Promise<ReadonlyMap<string, boolean>>,
	) => {
		if (open.has(key)) return;
		const asked = new Map(agents.map((agent) => [agent.id, agentMute(agent)]));
		open.set(key, asked);
		// A change announced from here on is read again.
		for (const id of asked.keys()) answered.add(id);
		try {
			const held = await question();
			if (disposed) return;
			recordHeldMutes(asked, held);
		} catch (error) {
			for (const id of asked.keys()) answered.delete(id);
			if (agentMuteUnsupported(error)) unsupported.add(profileId);
			else if (agentMuteRefused(error))
				for (const id of asked.keys()) refused.add(id);
			else resting.add(profileId);
		} finally {
			open.delete(key);
		}
		step();
	};

	const send = (profileId: string, agent: Agent, initial: boolean) => {
		// What a read on its way says of it may be from before or after this.
		open.get(profileId)?.delete(agent.id);
		void ask(agent.id, profileId, [agent], async () => {
			const { muted } = agentMute(agent);
			const held = await backends.set(
				profileId,
				{ agentId: agent.id, muted },
				{ initial },
			);
			return new Map([[agent.id, held]]);
		});
	};

	/** Tells each backend what it has yet to hear, and reads what was not read. */
	const step = () => {
		if (disposed) return;
		const profiles = new Set(
			useStore.getState().agents.map(agentManagerBackendProfileId),
		);
		for (const profileId of profiles) {
			if (!profileId || unsupported.has(profileId) || resting.has(profileId))
				continue;
			const unread: Agent[] = [];
			for (const agent of agentsOf(profileId)) {
				if (refused.has(agent.id) || open.has(agent.id)) continue;
				const news = agentMuteToSend(agentMute(agent));
				if (news) send(profileId, agent, news === "kept");
				else if (!answered.has(agent.id)) unread.push(agent);
			}
			const batch = unread.slice(0, AGENT_MUTE_BATCH);
			if (batch.length > 0)
				void ask(profileId, profileId, batch, () =>
					backends.read(
						profileId,
						batch.map(({ id }) => id),
					),
				);
		}
	};

	const unsubscribe = useStore.subscribe((state, previous) => {
		if (state.agents !== previous.agents) step();
	});
	const stopWatching = backends.watch((profileId, agentIds) => {
		unsupported.delete(profileId);
		resting.delete(profileId);
		for (const id of agentIds ?? agentsOf(profileId).map(({ id }) => id)) {
			answered.delete(id);
			refused.delete(id);
		}
		step();
	});
	const timer = setInterval(() => {
		resting.clear();
		step();
	}, MUTE_RETRY_MS);
	step();
	return () => {
		disposed = true;
		unsubscribe();
		stopWatching();
		clearInterval(timer);
	};
}
