import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { installAgentRuntimeChangeWatch } from "@/lib/agents/agentRuntimeChangeWatch";
import {
	type AgentRuntimeProjectionRefreshHintV1,
	installAgentRuntimeProjectionReconciliationRuntime,
} from "@/lib/agents/agentRuntimeProjectionReconciliationRuntime";
import {
	backendFeedRetryDelayMs,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import type { DureAgentRuntimeInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import type { DureAgentRuntimeChangeEventV1 } from "@/lib/ipc/dureAgentRuntimeChanges";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent, Project } from "@/types";

const project: Project = {
	id: "project-1",
	name: "Project",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

const nativeAgent = (id: string, backendProfileId = "local"): Agent =>
	agentFixture({
		id,
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			workspaceId: `workspace-${id}`,
			backendProfileId,
		}),
	});

function fakeBackends() {
	const feeds = new Map<
		string,
		{ emit(event: DureAgentRuntimeChangeEventV1): void; closed: boolean }
	>();
	const subscribe: SubscribeBackendFeed<DureAgentRuntimeChangeEventV1> = vi.fn(
		async (profileId, onEvent) => {
			const feed = {
				closed: false,
				emit: (event: DureAgentRuntimeChangeEventV1) => {
					if (!feed.closed) onEvent(event);
				},
			};
			feeds.set(profileId, feed);
			return {
				close: vi.fn(async () => {
					feed.closed = true;
				}),
			};
		},
	);
	return { feeds, subscribe };
}

async function flush(): Promise<void> {
	for (let index = 0; index < 5; index += 1) await Promise.resolve();
}

const cleanups: Array<() => void> = [];

function install() {
	const hints: AgentRuntimeProjectionRefreshHintV1[] = [];
	const backends = fakeBackends();
	cleanups.push(
		installAgentRuntimeChangeWatch(
			(hint) => hints.push(hint),
			backends.subscribe,
		),
	);
	return { hints, ...backends };
}

const hinted = (hints: AgentRuntimeProjectionRefreshHintV1[]) =>
	hints.map((hint) => hint.agentId);

beforeEach(() => {
	vi.useFakeTimers();
	useStore.setState({
		agents: [nativeAgent("agent-1"), nativeAgent("agent-2")],
		projects: [project],
	});
});

afterEach(() => {
	for (const stop of cleanups.splice(0).reverse()) stop();
	vi.useRealTimers();
	useStore.setState({ agents: [], projects: [] });
});

it("passes named runtime changes to child discovery even before the child is listed", async () => {
	const { feeds, subscribe } = fakeBackends();
	const changed = vi.fn();
	const refresh = vi.fn();
	cleanups.push(installAgentRuntimeChangeWatch(refresh, subscribe, changed));
	await flush();
	feeds.get("local")?.emit({ kind: "changed", agentIds: ["child"] });
	feeds.get("local")?.emit({ kind: "resync" });
	expect(changed).toHaveBeenCalledExactlyOnceWith("local", ["child"]);
	expect(hinted(refresh.mock.calls.map(([hint]) => hint))).toEqual(["agent-1", "agent-2"]);
});

it("hints each Agent the backend names, as new evidence from the backend each time", async () => {
	const { feeds, hints, subscribe } = install();
	await flush();
	expect(subscribe).toHaveBeenCalledOnce();
	// Opening the feed alone asks nothing: startup reads come from the census.
	expect(hints).toEqual([]);

	feeds
		.get("local")
		?.emit({ kind: "changed", agentIds: ["agent-1", "agent-gone"] });
	feeds.get("local")?.emit({ kind: "changed", agentIds: ["agent-1"] });

	expect(hinted(hints)).toEqual(["agent-1", "agent-1"]);
	expect(hints.every((hint) => hint.origin === "backend")).toBe(true);
	expect(hints[0]?.evidence).not.toBe(hints[1]?.evidence);
});

it("hints every Agent of the backend on a resync, and only that backend's", async () => {
	useStore.setState({
		agents: [
			nativeAgent("agent-1"),
			nativeAgent("agent-2"),
			nativeAgent("agent-remote", "ssh-build"),
		],
	});
	const { feeds, hints, subscribe } = install();
	await flush();
	expect(subscribe).toHaveBeenCalledTimes(2);

	feeds.get("local")?.emit({ kind: "resync" });
	expect(hinted(hints)).toEqual(["agent-1", "agent-2"]);

	feeds.get("ssh-build")?.emit({ kind: "changed", agentIds: ["agent-1"] });
	expect(hinted(hints)).toEqual(["agent-1", "agent-2"]);
});

it("rereads a backend's Agents after its feed reopens from a failure", async () => {
	const { feeds, hints, subscribe } = install();
	await flush();
	feeds.get("local")?.emit({
		kind: "error",
		error: new Error("gone") as never,
	});
	expect(hints).toEqual([]);

	await vi.advanceTimersByTimeAsync(backendFeedRetryDelayMs(0));
	expect(subscribe).toHaveBeenCalledTimes(2);
	// Changes during the gap may have been missed.
	expect(hinted(hints)).toEqual(["agent-1", "agent-2"]);
});

it("watches a Chat with no terminal and ignores agents with no backend route", async () => {
	useStore.setState({ agents: [agentFixture()] });
	const { subscribe, feeds, hints } = install();
	await flush();
	expect(subscribe).not.toHaveBeenCalled();

	useStore.setState({
		agents: [
			agentFixture({
				id: "agent-chat",
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: "local",
					interactionSessionId: "interaction-chat",
				},
			}),
		],
	});
	await flush();
	expect(subscribe).toHaveBeenCalledWith("local", expect.any(Function));
	expect(hints).toMatchObject([
		{ agentId: "agent-chat", backendProfileId: "local", origin: "backend" },
	]);
	feeds.get("local")?.emit({ kind: "changed", agentIds: ["agent-chat"] });
	expect(hinted(hints)).toEqual(["agent-chat", "agent-chat"]);
	expect(hints[0]?.evidence).not.toBe(hints[1]?.evidence);
});

/** What the backend committed for an Agent another client rehosted: the
 * same Agent on a new Session. */
function rehostedOnBackend(
	agentId: string,
): Extract<DureAgentRuntimeInspectResultV1, { state: "stable" }> {
	const routeAuthority = testDureBackendRouteAuthority(
		"backend-1",
		"generation-1",
	);
	return {
		state: "stable",
		backend: routeAuthority.backend,
		backendProfileId: "local",
		routeAuthority,
		agentId,
		selectionRevision: 2,
		providerId: "codex",
		executionProfile: { kind: "provider_default" },
		providerConversationRef: null,
		interactionProfile: "native_cli",
		sessionId: `rehosted-${agentId}`,
		workspaceId: `workspace-${agentId}`,
		launchIdempotencyKey: null,
		stopFence: stopFenceFixture({ terminalEpoch: `rehosted-${agentId}` }),
		launchSelection: { model: null, effort: null, permissionMode: "default" },
	};
}

/** A backend that admits 16 reads at a time, as the control plane does, and
 * refuses the rest as busy; `refuseFirst` also refuses an Agent's first read. */
function busyBackend(refuseFirst: (agentId: string) => boolean = () => false) {
	let inFlight = 0;
	let mostInFlight = 0;
	const reads = new Map<string, number>();
	const inspect = vi.fn(async ({ agentId }: { agentId: string }) => {
		inFlight += 1;
		mostInFlight = Math.max(mostInFlight, inFlight);
		const attempt = (reads.get(agentId) ?? 0) + 1;
		reads.set(agentId, attempt);
		try {
			await new Promise((done) => setTimeout(done, 5));
			if (inFlight > 16 || (attempt === 1 && refuseFirst(agentId))) {
				throw new Error("backend_busy");
			}
			return rehostedOnBackend(agentId);
		} finally {
			inFlight -= 1;
		}
	});
	return { inspect, mostInFlight: () => mostInFlight, reads };
}

async function resyncFortyAgents(backend: ReturnType<typeof busyBackend>) {
	const agents = Array.from({ length: 40 }, (_, index) =>
		nativeAgent(`agent-${index + 1}`),
	);
	useStore.setState({ agents });
	const project = vi.fn();
	const warn = vi.fn();
	const reconciler = installAgentRuntimeProjectionReconciliationRuntime({
		subscribeCensus: () => () => undefined,
		snapshot: () => useStore.getState(),
		inspect: backend.inspect,
		project,
		projectAtRest: vi.fn(),
		convergeUnmanaged: vi.fn(),
		warn,
	});
	cleanups.push(reconciler.stop);
	const { feeds } = (() => {
		const backends = fakeBackends();
		cleanups.push(
			installAgentRuntimeChangeWatch(reconciler.request, backends.subscribe),
		);
		return backends;
	})();
	await flush();
	// The backend restarted: every Agent it holds may have changed.
	feeds.get("local")?.emit({ kind: "resync" });
	await vi.runAllTimersAsync();
	return { agents, project, warn };
}

it("settles all 40 Agents of a resync without overrunning the backend", async () => {
	const backend = busyBackend();
	const { agents, project, warn } = await resyncFortyAgents(backend);

	expect(backend.mostInFlight()).toBeLessThanOrEqual(4);
	expect(warn).not.toHaveBeenCalled();
	expect(project.mock.calls.map(([agentId]) => agentId).sort()).toEqual(
		agents.map((agent) => agent.id).sort(),
	);
});

it("reads a refused backend announcement again until its Agent settles", async () => {
	const refused = (agentId: string) => Number(agentId.split("-")[1]) % 3 === 0;
	const backend = busyBackend(refused);
	const { agents, project, warn } = await resyncFortyAgents(backend);

	expect(warn).not.toHaveBeenCalled();
	expect(project.mock.calls.map(([agentId]) => agentId).sort()).toEqual(
		agents.map((agent) => agent.id).sort(),
	);
	for (const agent of agents) {
		expect(backend.reads.get(agent.id)).toBe(refused(agent.id) ? 2 : 1);
	}
});

it("checks a restarted terminal once on opening because the census cannot report schedule delivery", async () => {
	const moved = nativeAgent("moved");
	moved.runtimeBinding = managedBindingFixture({
		sessionId: moved.sessionId,
		stopFence: stopFenceFixture(),
	});
	useStore.setState({ agents: [moved, nativeAgent("ordinary")] });
	const { hints } = install();
	await flush();
	expect(hinted(hints)).toEqual(["moved"]);
});

it("reads an agent again on opening while its record shows a change kept for its rest", async () => {
	const waiting: Agent = {
		...nativeAgent("waiting"),
		atRest: {
			changeId: "change-1",
			askedRevision: 7,
			choice: { model: { id: "opus" } },
			askedAtMs: 1,
			deadlineMs: 2,
		},
	};
	useStore.setState({ agents: [waiting, nativeAgent("ordinary")] });
	const { hints } = install();
	await flush();
	expect(hinted(hints)).toEqual(["waiting"]);
});
