// Whether each Agent's Run was given its name, as the backend's Run catalog
// says (`agentNameSupplied`). The title authority (`paneTitle.ts`) titles an
// Agent by a given name ahead of what its runtime reports, so a lead started
// with `dure run --name` reads as itself rather than as its project folder.
// The main window reads the fact once for each Agent a Run started, Agents
// projected before the fact existed included, and keeps it on the Agent.
// Nothing here renames an Agent: a person's rename still wins.
import {
	type AgentCanonicalSpawnV1,
	sameAgentCanonicalSpawn,
} from "@/lib/agents/agentCanonicalSpawn";
import { createDureBackendRequester } from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";
import { scheduledRunDigest } from "@/lib/workspace/pane/paneTitle";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How long an Agent whose read failed waits before it is read again. Each
 * failure in a row doubles the wait, up to AGENT_RUN_NAME_MAX_RETRY_MS. */
export const AGENT_RUN_NAME_RETRY_MS = 60_000;
export const AGENT_RUN_NAME_MAX_RETRY_MS = 30 * 60_000;

interface RunName {
	nameSupplied: boolean;
	scheduleName?: string;
}

// An existing scheduled Run may have gained or lost its label. The main
// window reads each one once, even if it already knows the slug was generated.
function needsRunName(agent: Agent): boolean {
	return agent.nameSupplied === undefined || scheduledRunDigest(agent) !== undefined;
}

export interface AgentRunNameRuntimeDependencies {
	readAgents: () => readonly Agent[];
	/** Called when the Agents change. */
	subscribe: (listener: () => void) => () => void;
	/** The Run's fact, or undefined when its backend's catalog does not say
	 * (it predates the fact, or no longer lists the Run). */
	readName: (
		run: AgentCanonicalSpawnV1,
	) => Promise<RunName | undefined>;
	record: (
		agentId: string,
		run: AgentCanonicalSpawnV1,
		name: RunName,
	) => void;
	now: () => number;
	setTimeout: (
		listener: () => void,
		delayMs: number,
	) => ReturnType<typeof setTimeout>;
	clearTimeout: (timer: ReturnType<typeof setTimeout>) => void;
}

/** The Run's fact in one `agent_spawn.list` page, by its operation. */
export function listedRunName(
	result: unknown,
	operationId: string,
): RunName | undefined {
	const runs = asRecord(result)?.runs;
	if (!Array.isArray(runs)) {
		throw new Error("The backend's Run catalog page is invalid.");
	}
	const entry = runs
		.map(asRecord)
		.find((run) => run?.operationId === operationId);
	const supplied = entry?.agentNameSupplied;
	if (typeof supplied !== "boolean") return undefined;
	const label = entry?.scheduleName;
	return !supplied && typeof label === "string" && label.trim()
		? { nameSupplied: false, scheduleName: label.trim() }
		: { nameSupplied: supplied, scheduleName: undefined };
}

async function readRunName(
	run: AgentCanonicalSpawnV1,
): Promise<RunName | undefined> {
	const request = createDureBackendRequester({
		profileId: run.backendProfileId,
		invalidResponseCode: "agent_run_name_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_run_name_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_run_name_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const response = await request(
		"agent_spawn.list",
		{ schemaVersion: 1, selector: run.operationId },
		{ kind: "complete_selected_snapshot" },
	);
	return listedRunName(response.result, run.operationId);
}

/** Keeps the fact on the Agent the Run still names, unless it has one. */
function recordRunName(
	agentId: string,
	run: AgentCanonicalSpawnV1,
	name: RunName,
): void {
	const awaiting = (agent: Agent) =>
		agent.id === agentId &&
		needsRunName(agent) &&
		(agent.nameSupplied !== name.nameSupplied || agent.scheduleName !== name.scheduleName) &&
		sameAgentCanonicalSpawn(agent.canonicalSpawn, run);
	useStore.setState((state) =>
		state.agents.some(awaiting)
			? {
					agents: state.agents.map((agent) =>
						awaiting(agent) ? { ...agent, ...name } : agent,
					),
				}
			: state,
	);
}

const defaultDependencies: AgentRunNameRuntimeDependencies = {
	readAgents: () => useStore.getState().agents,
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		}),
	readName: readRunName,
	record: recordRunName,
	now: () => Date.now(),
	setTimeout: (listener, delayMs) => setTimeout(listener, delayMs),
	clearTimeout: (timer) => clearTimeout(timer),
};

/** Reads one Agent at a time, so a backlog of Agents projected before the
 * fact existed is a short series of small reads, once. An Agent whose read
 * fails waits its own backoff while the others are read. */
export function installAgentRunNameRuntime(
	deps: AgentRunNameRuntimeDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	let reading = false;
	let retry: ReturnType<typeof setTimeout> | undefined;
	// Each Agent's Run this window has read, answered or not. One whose
	// backend did not say is asked again by the next main window.
	const asked = new Set<string>();
	const askedKey = (agentId: string, run: AgentCanonicalSpawnV1) =>
		`${agentId}\u0000${run.backendProfileId}\u0000${run.operationId}`;
	// Agents whose last reads failed: how many in a row, and when the next
	// one is due.
	const failing = new Map<string, { failures: number; dueAtMs: number }>();

	/** The next Agent to read, if one is due; Agents that no longer wait
	 * for their fact stop waiting for a retry. */
	const nextRun = () => {
		const now = deps.now();
		const waiting = new Set<string>();
		let next: { agentId: string; run: AgentCanonicalSpawnV1 } | undefined;
		for (const agent of deps.readAgents()) {
			const run = agent.canonicalSpawn;
			if (!run || !needsRunName(agent)) continue;
			const key = askedKey(agent.id, run);
			if (asked.has(key)) continue;
			waiting.add(key);
			if (!next && (failing.get(key)?.dueAtMs ?? now) <= now) {
				next = { agentId: agent.id, run };
			}
		}
		for (const key of failing.keys()) {
			if (!waiting.has(key)) failing.delete(key);
		}
		return next;
	};

	/** Wake for the earliest Agent whose retry is due. */
	const scheduleRetry = () => {
		if (retry !== undefined) deps.clearTimeout(retry);
		retry = undefined;
		if (failing.size === 0) return;
		const due = Math.min(
			...Array.from(failing.values(), (entry) => entry.dueAtMs),
		);
		retry = deps.setTimeout(
			() => {
				retry = undefined;
				read();
			},
			Math.max(0, due - deps.now()),
		);
	};

	const read = () => {
		if (disposed || reading) return;
		const next = nextRun();
		if (!next) {
			scheduleRetry();
			return;
		}
		const key = askedKey(next.agentId, next.run);
		reading = true;
		void Promise.resolve()
			.then(() => deps.readName(next.run))
			.then(
				(name) => {
					asked.add(key);
					failing.delete(key);
					if (name !== undefined && !disposed) {
						deps.record(next.agentId, next.run, name);
					}
				},
				() => {
					const failures = (failing.get(key)?.failures ?? 0) + 1;
					failing.set(key, {
						failures,
						dueAtMs:
							deps.now() +
							Math.min(
								AGENT_RUN_NAME_RETRY_MS * 2 ** (failures - 1),
								AGENT_RUN_NAME_MAX_RETRY_MS,
							),
					});
				},
			)
			.finally(() => {
				reading = false;
				read();
			});
	};

	const unsubscribe = deps.subscribe(read);
	read();
	return () => {
		if (disposed) return;
		disposed = true;
		unsubscribe();
		if (retry !== undefined) deps.clearTimeout(retry);
	};
}
