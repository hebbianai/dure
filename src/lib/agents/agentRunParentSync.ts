// Each Agent's Run parent, as the backend's Run registry records it (#1054).
// A Run records once the Session or Agent it was started from. This client
// copies that into `runParent` when it presents the Run, so a Run presented
// before the client kept parents has none, and the lead a parent Session
// names is only what this client knew then. The registry owns both, and
// names the Agent its own journals recorded on a parent Session however
// often that Agent's Session was replaced since. The main window asks each
// backend once per app session about the Agents it runs and records the
// answer; the relation forest reads it like any recorded parent. Nothing here
// reads names or messages, and an Agent without a Run record stays as it is.
import {
	type AgentRunParentV1,
	withReportedAgentRunParents,
} from "@/lib/agents/agentRunParent";
import { managedBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	AGENT_RUN_PARENTS_BATCH,
	agentRunParentsUnsupported,
	readAgentRunParents,
} from "@/lib/ipc/dureAgentRunParents";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** A read that failed is tried again on this backstop, or sooner when the
 * Agents change. One that succeeded is never repeated in the app session. */
const RUN_PARENT_RETRY_MS = 60_000;

export interface AgentRunParentSyncDependencies {
	readAgents(): readonly Agent[];
	/** Called when the Agent list changes. */
	subscribe(listener: () => void): () => void;
	read(
		backendProfileId: string,
		agentIds: readonly string[],
	): Promise<ReadonlyMap<string, AgentRunParentV1>>;
	record(reported: ReadonlyMap<string, AgentRunParentV1>): void;
	setInterval(
		listener: () => void,
		intervalMs: number,
	): ReturnType<typeof setInterval>;
	clearInterval(timer: ReturnType<typeof setInterval>): void;
}

const defaultDependencies: AgentRunParentSyncDependencies = {
	readAgents: () => useStore.getState().agents,
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		}),
	read: (backendProfileId, agentIds) =>
		readAgentRunParents(backendProfileId, agentIds),
	record: (reported) =>
		useStore.setState((state) => {
			const agents = withReportedAgentRunParents(state.agents, reported);
			return agents === state.agents ? state : { agents: [...agents] };
		}),
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
};

/** The backend that keeps an Agent's Run record: the one its runtime runs
 * on. */
function runBackendProfileId(agent: Agent): string | undefined {
	const profile = agent.interactionProfile;
	return profile?.kind === "structured_protocol"
		? profile.backendProfileId
		: managedBackendProfileId(agent);
}

/** The Agents not yet answered for, by the backend to ask. */
function pendingByBackend(
	agents: readonly Agent[],
	answered: ReadonlySet<string>,
	unsupported: ReadonlySet<string>,
): Map<string, string[]> {
	const pending = new Map<string, string[]>();
	for (const agent of agents) {
		const profileId = runBackendProfileId(agent);
		if (
			!profileId ||
			unsupported.has(profileId) ||
			answered.has(answerKey(profileId, agent.id))
		) {
			continue;
		}
		const ids = pending.get(profileId);
		if (ids) ids.push(agent.id);
		else pending.set(profileId, [agent.id]);
	}
	return pending;
}

function answerKey(profileId: string, agentId: string): string {
	return `${profileId}\u0000${agentId}`;
}

/** Records each Agent's Run parent from its backend's Run registry. */
export function installAgentRunParentSync(
	deps: AgentRunParentSyncDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	let syncing = false;
	let again = false;
	const answered = new Set<string>();
	const unsupported = new Set<string>();

	const ask = async (profileId: string, agentIds: readonly string[]) => {
		for (
			let offset = 0;
			offset < agentIds.length && !disposed;
			offset += AGENT_RUN_PARENTS_BATCH
		) {
			const batch = agentIds.slice(offset, offset + AGENT_RUN_PARENTS_BATCH);
			try {
				const reported = await deps.read(profileId, batch);
				if (disposed) return;
				deps.record(reported);
				for (const agentId of batch) answered.add(answerKey(profileId, agentId));
			} catch (error) {
				// An unreachable or busy backend is asked again later; one that
				// predates the read is not asked again this session.
				if (agentRunParentsUnsupported(error)) unsupported.add(profileId);
				return;
			}
		}
	};

	const sync = async () => {
		if (disposed) return;
		if (syncing) {
			again = true;
			return;
		}
		syncing = true;
		try {
			do {
				again = false;
				const pending = pendingByBackend(
					deps.readAgents(),
					answered,
					unsupported,
				);
				await Promise.all(
					[...pending].map(([profileId, agentIds]) => ask(profileId, agentIds)),
				);
			} while (again && !disposed);
		} finally {
			syncing = false;
		}
	};

	const unsubscribe = deps.subscribe(() => void sync());
	const timer = deps.setInterval(() => void sync(), RUN_PARENT_RETRY_MS);
	void sync();

	return () => {
		if (disposed) return;
		disposed = true;
		unsubscribe();
		deps.clearInterval(timer);
	};
}
