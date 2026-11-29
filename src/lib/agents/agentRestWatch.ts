// This window's one record of when each agent, and each provider in a plain
// shell pane, came to rest (agentIdle's sightings). It is installed beside
// the attention watch for the whole life of the window, independent of any
// view, and follows what that watch publishes (each Agent's display state)
// and each shell pane's mark, read as the shell's row reads it
// (shellPaneState). So a turn that ends while no list is open is still timed
// from its end, and a list that mounts later only reads the record.
import { create } from "zustand";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	type AgentRestFacts,
	nextRestSightings,
	type RestSighting,
} from "@/lib/agents/agentIdle";
import { shellRelationNodeIndexOf } from "@/lib/agents/relations/shellRelationNodes";
import { shellPaneProvider, shellPaneState } from "@/lib/spaces/shellRow";
import { createSpacesSessionMetadataSelector } from "@/lib/spaces/spacesSessionMetadata";
import { type AppState, useStore } from "@/store";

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

/** Each plain shell pane a provider was found running in, by its terminal
 * session: the panes the Work list lists shells from (the saved layouts'
 * shell nodes). */
function sessionFacts(
	state: AppState,
	endedSessions: Readonly<Record<string, true>>,
): AgentRestFacts[] {
	const facts = {
		sessionAgentPin: state.sessionAgentPin,
		sessionAgent: state.sessionAgent,
		sessionAgentRuntimeState: state.sessionAgentRuntimeState,
		endedSessions,
	};
	return shellRelationNodeIndexOf(state).nodes.flatMap((node) =>
		node.panes.flatMap((pane) =>
			shellPaneProvider(pane.sessionId, facts) === null
				? []
				: [{ key: pane.sessionId, state: shellPaneState(pane, facts) }],
		),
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
	// Which Hmux Sessions the Host lists as ended, as the Spaces rows read it.
	// The metadata is replaced on every Host change; this projection only
	// when what Spaces reads of it changes.
	const sessionMetadata = createSpacesSessionMetadataSelector();
	let ended = sessionMetadata(useStore.getState()).endedByMetadataKey;
	const recompute = () => {
		const nowMs = Date.now();
		agents = nextRestSightings(agents, agentFacts(), nowMs);
		sessions = nextRestSightings(
			sessions,
			sessionFacts(useStore.getState(), ended),
			nowMs,
		);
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
		const endedNow = sessionMetadata(state).endedByMetadataKey;
		if (
			endedNow !== ended ||
			state.agents !== previous.agents ||
			state.agentActivity !== previous.agentActivity ||
			state.layouts !== previous.layouts ||
			state.spaces !== previous.spaces ||
			state.sessionAgent !== previous.sessionAgent ||
			state.sessionAgentPin !== previous.sessionAgentPin ||
			state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState
		) {
			ended = endedNow;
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
