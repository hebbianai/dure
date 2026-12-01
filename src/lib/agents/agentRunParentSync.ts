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
	reconciledAgentRunParent,
	withReportedAgentRunParents,
} from "@/lib/agents/agentRunParent";
import { managedBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	AGENT_RUN_PARENTS_BATCH,
	type AgentRunParentsReadV1,
	agentRunParentsUnsupported,
	readAgentRunParents,
} from "@/lib/ipc/dureAgentRunParents";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How often the backstop retries the Agents whose read failed. */
const RETRY_TICK_MS = 60_000;
/** An Agent's first retry waits one tick; each failure after doubles that,
 * up to this. */
const RETRY_MAX_MS = 16 * RETRY_TICK_MS;

export interface AgentRunParentSyncDependencies {
	readAgents(): readonly Agent[];
	/** Called when the Agent list changes. */
	subscribe(listener: () => void): () => void;
	read(
		backendProfileId: string,
		agentIds: readonly string[],
	): Promise<AgentRunParentsReadV1>;
	record(reported: ReadonlyMap<string, AgentRunParentV1>): void;
	now(): number;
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
	now: () => Date.now(),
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

function answerKey(profileId: string, agentId: string): string {
	return `${profileId}\u0000${agentId}`;
}

/** An Agent whose read failed, and when it may be asked again. */
interface Failure {
	readonly attempts: number;
	readonly dueAt: number;
}

/** Records each Agent's Run parent from its backend's Run registry. A new
 * Agent is asked as soon as the list changes; one whose read failed waits
 * for the backstop, with backoff, so a failing backend is not asked again
 * on every list change. An answer stays held for the app session: when a
 * later write of the Agent list drops it, as a rehydration from storage
 * written before the answer can, it is recorded again without asking. */
export function installAgentRunParentSync(
	deps: AgentRunParentSyncDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	let syncing = false;
	let again = false;
	let retryAgain = false;
	/** Each answered Agent's parent, undefined when its Run recorded none. */
	const answered = new Map<string, AgentRunParentV1 | undefined>();
	const failed = new Map<string, Failure>();
	const unsupported = new Set<string>();

	const fail = (key: string) => {
		const attempts = (failed.get(key)?.attempts ?? 0) + 1;
		const wait = Math.min(RETRY_TICK_MS * 2 ** (attempts - 1), RETRY_MAX_MS);
		failed.set(key, { attempts, dueAt: deps.now() + wait });
	};

	/** The Agents to ask now, by the backend to ask. */
	const pending = (retryDue: boolean) => {
		const now = deps.now();
		const byBackend = new Map<string, string[]>();
		for (const agent of deps.readAgents()) {
			const profileId = runBackendProfileId(agent);
			if (!profileId || unsupported.has(profileId)) continue;
			const key = answerKey(profileId, agent.id);
			const failure = failed.get(key);
			if (
				answered.has(key) ||
				(failure && !(retryDue && failure.dueAt <= now))
			) {
				continue;
			}
			const ids = byBackend.get(profileId);
			if (ids) ids.push(agent.id);
			else byBackend.set(profileId, [agent.id]);
		}
		return byBackend;
	};

	const ask = async (profileId: string, agentIds: readonly string[]) => {
		for (
			let offset = 0;
			offset < agentIds.length && !disposed;
			offset += AGENT_RUN_PARENTS_BATCH
		) {
			const batch = agentIds.slice(offset, offset + AGENT_RUN_PARENTS_BATCH);
			let read: AgentRunParentsReadV1;
			try {
				read = await deps.read(profileId, batch);
			} catch (error) {
				// A backend that predates the read is not asked again this app
				// session; any other failure waits for its retry, and the next
				// batch is still asked.
				if (agentRunParentsUnsupported(error)) {
					unsupported.add(profileId);
					return;
				}
				for (const agentId of batch) fail(answerKey(profileId, agentId));
				continue;
			}
			if (disposed) return;
			deps.record(read.parents);
			for (const agentId of batch) {
				const key = answerKey(profileId, agentId);
				if (read.unread.has(agentId)) {
					fail(key);
				} else {
					answered.set(key, read.parents.get(agentId));
					failed.delete(key);
				}
			}
		}
	};

	/** Answers the Agent list no longer records, recorded again. */
	const restore = () => {
		const lost = new Map<string, AgentRunParentV1>();
		for (const agent of deps.readAgents()) {
			const profileId = runBackendProfileId(agent);
			if (!profileId) continue;
			const parent = answered.get(answerKey(profileId, agent.id));
			if (parent && reconciledAgentRunParent(agent.runParent, parent)) {
				lost.set(agent.id, parent);
			}
		}
		if (lost.size > 0) deps.record(lost);
	};

	const sync = async (retryDue: boolean) => {
		if (disposed) return;
		restore();
		if (syncing) {
			again = true;
			retryAgain ||= retryDue;
			return;
		}
		syncing = true;
		try {
			let retry = retryDue;
			do {
				again = false;
				retryAgain = false;
				await Promise.all(
					[...pending(retry)].map(([profileId, agentIds]) =>
						ask(profileId, agentIds),
					),
				);
				retry = retryAgain;
			} while (again && !disposed);
		} finally {
			syncing = false;
		}
	};

	const unsubscribe = deps.subscribe(() => void sync(false));
	const timer = deps.setInterval(() => void sync(true), RETRY_TICK_MS);
	void sync(false);

	return () => {
		if (disposed) return;
		disposed = true;
		unsubscribe();
		deps.clearInterval(timer);
	};
}
