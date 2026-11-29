// This window's one record of when each agent, and each provider in a plain
// shell pane, came to rest (agentIdle's sightings). It is installed beside
// the attention watch for the whole life of the window, independent of any
// view, and follows what that watch publishes (each Agent's display state)
// and what the Host reports for each shell's session. So a turn that ends
// while no list is open is still timed from its end, and a list that mounts
// later only reads the record.
import { create } from "zustand";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	type AgentRestFacts,
	nextRestSightings,
	type RestSighting,
} from "@/lib/agents/agentIdle";
import { sessionRuntimeDisplayState } from "@/lib/sessions/runtime/sessionRuntimeDisplayState";
import { shellPaneProvider, shellRowState } from "@/lib/spaces/shellRow";
import { useStore } from "@/store";

/** The rests the window has seen; an entry that does not rest has none. */
interface AgentRests {
	/** Agents, by Agent id. */
	readonly agents: Readonly<Record<string, RestSighting>>;
	/** Providers in plain shell panes, by the pane's terminal session id. */
	readonly sessions: Readonly<Record<string, RestSighting>>;
}

export const useAgentRests = create<AgentRests>(() => ({
	agents: {},
	sessions: {},
}));

function agentFacts(): AgentRestFacts[] {
	const { agents, agentActivity } = useStore.getState();
	const { displayStates } = useAgentAttention.getState();
	return agents.map((agent) => ({
		key: agent.id,
		state: displayStates[agent.id],
		lifecycle: agentActivity[agent.id],
	}));
}

/** Every session a provider was found running in, read as its shell row's
 * mark reads it. An ended session rests whether or not its row knows yet. */
function sessionFacts(): AgentRestFacts[] {
	const state = useStore.getState();
	const ids = new Set([
		...Object.keys(state.sessionAgent),
		...Object.keys(state.sessionAgentPin),
	]);
	return [...ids].flatMap((id) =>
		shellPaneProvider(id, state) === null
			? []
			: [
					{
						key: id,
						state: shellRowState({
							displayState: sessionRuntimeDisplayState(
								state.sessionAgentRuntimeState[id],
							),
						}),
					},
				],
	);
}

/** The sightings that are rests, keeping the published record when none
 * changed so readers re-render only on a change. */
function publishedRests(
	sightings: ReadonlyMap<string, RestSighting>,
	published: Readonly<Record<string, RestSighting>>,
): Readonly<Record<string, RestSighting>> {
	const rests = Object.fromEntries(
		[...sightings].filter(([, sighting]) => sighting.kind !== "busy"),
	);
	const keys = Object.keys(rests);
	return keys.length === Object.keys(published).length &&
		keys.every((key) => rests[key] === published[key])
		? published
		: rests;
}

/** Starts the window's rest watch; returns its stop. */
export function installAgentRestWatch(): () => void {
	let agents: ReadonlyMap<string, RestSighting> = new Map();
	let sessions: ReadonlyMap<string, RestSighting> = new Map();
	const recompute = () => {
		const nowMs = Date.now();
		agents = nextRestSightings(agents, agentFacts(), nowMs);
		sessions = nextRestSightings(sessions, sessionFacts(), nowMs);
		const published = useAgentRests.getState();
		const next = {
			agents: publishedRests(agents, published.agents),
			sessions: publishedRests(sessions, published.sessions),
		};
		if (
			next.agents !== published.agents ||
			next.sessions !== published.sessions
		) {
			useAgentRests.setState(next);
		}
	};
	const unsubStore = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.agentActivity !== previous.agentActivity ||
			state.sessionAgent !== previous.sessionAgent ||
			state.sessionAgentPin !== previous.sessionAgentPin ||
			state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState
		) {
			recompute();
		}
	});
	const unsubAttention = useAgentAttention.subscribe((state, previous) => {
		if (state.displayStates !== previous.displayStates) recompute();
	});
	recompute();
	return () => {
		unsubStore();
		unsubAttention();
	};
}
