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
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How long a backend whose read failed is left alone before its Agents are
 * read again. */
export const AGENT_RUN_NAME_RETRY_MS = 60_000;

export interface AgentRunNameRuntimeDependencies {
	readAgents: () => readonly Agent[];
	/** Called when the Agents change. */
	subscribe: (listener: () => void) => () => void;
	/** The Run's fact, or undefined when its backend's catalog does not say
	 * (it predates the fact, or no longer lists the Run). */
	readNameSupplied: (
		run: AgentCanonicalSpawnV1,
	) => Promise<boolean | undefined>;
	record: (
		agentId: string,
		run: AgentCanonicalSpawnV1,
		supplied: boolean,
	) => void;
	setTimeout: (
		listener: () => void,
		delayMs: number,
	) => ReturnType<typeof setTimeout>;
	clearTimeout: (timer: ReturnType<typeof setTimeout>) => void;
}

/** The Run's fact in one `agent_spawn.list` page, by its operation. */
export function listedRunNameSupplied(
	result: unknown,
	operationId: string,
): boolean | undefined {
	const runs = asRecord(result)?.runs;
	if (!Array.isArray(runs)) {
		throw new Error("The backend's Run catalog page is invalid.");
	}
	const supplied = runs
		.map(asRecord)
		.find((run) => run?.operationId === operationId)?.agentNameSupplied;
	return typeof supplied === "boolean" ? supplied : undefined;
}

async function readRunNameSupplied(
	run: AgentCanonicalSpawnV1,
): Promise<boolean | undefined> {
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
	return listedRunNameSupplied(response.result, run.operationId);
}

/** Keeps the fact on the Agent the Run still names, unless it has one. */
function recordRunNameSupplied(
	agentId: string,
	run: AgentCanonicalSpawnV1,
	supplied: boolean,
): void {
	const awaiting = (agent: Agent) =>
		agent.id === agentId &&
		agent.nameSupplied === undefined &&
		sameAgentCanonicalSpawn(agent.canonicalSpawn, run);
	useStore.setState((state) =>
		state.agents.some(awaiting)
			? {
					agents: state.agents.map((agent) =>
						awaiting(agent) ? { ...agent, nameSupplied: supplied } : agent,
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
	readNameSupplied: readRunNameSupplied,
	record: recordRunNameSupplied,
	setTimeout: (listener, delayMs) => setTimeout(listener, delayMs),
	clearTimeout: (timer) => clearTimeout(timer),
};

/** Reads one Agent at a time, so a backlog of Agents projected before the
 * fact existed is a short series of small reads, once. */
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
	// Backends whose last read failed, left alone until the retry.
	const failing = new Set<string>();

	const nextRun = () => {
		for (const agent of deps.readAgents()) {
			const run = agent.canonicalSpawn;
			if (
				run &&
				agent.nameSupplied === undefined &&
				!asked.has(askedKey(agent.id, run)) &&
				!failing.has(run.backendProfileId)
			) {
				return { agentId: agent.id, run };
			}
		}
		return undefined;
	};

	const read = () => {
		if (disposed || reading) return;
		const next = nextRun();
		if (!next) return;
		reading = true;
		void Promise.resolve()
			.then(() => deps.readNameSupplied(next.run))
			.then(
				(supplied) => {
					asked.add(askedKey(next.agentId, next.run));
					if (supplied !== undefined && !disposed) {
						deps.record(next.agentId, next.run, supplied);
					}
				},
				() => {
					failing.add(next.run.backendProfileId);
					retry ??= deps.setTimeout(() => {
						retry = undefined;
						failing.clear();
						read();
					}, AGENT_RUN_NAME_RETRY_MS);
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
