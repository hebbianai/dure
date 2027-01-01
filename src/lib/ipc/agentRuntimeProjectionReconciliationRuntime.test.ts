import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import { omitRemovedAgentRecords } from "@/lib/agents/removedAgentRecords";
import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import { installAgentRuntimeProjectionReconciliationRuntime } from "@/lib/agents/agentRuntimeProjectionReconciliationRuntime";
import { projectAgentRuntimeAtRest, projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import type { HmuxControlPlaneCensus, HmuxSessionSummary } from "@/lib/ipc";
import type { DureAgentRuntimeInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";
import {
	agentFixture,
	hmuxSessionSummaryFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import {
	agentRuntimeBackendEnvelope,
	agentRuntimeProjectionContext,
} from "@/test/dureAgentRuntimeFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent, Project, SshHostConfig } from "@/types";

// The test WebView has no native bridge. Do not leave its unrelated durable-store
// notifications waiting for bridge readiness across fake-clock tests.
vi.mock("@/lib/workspace/window/durableStoreBroadcast", () => ({
	publishDurableStoreChanged: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
	...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
	invoke: vi.fn(),
}));

function project(): Project {
	return {
		id: "project-1",
		name: "Project",
		path: "/repo",
		kind: "local",
		isRepo: true,
	};
}

function nativeAgent(index = 1): Agent {
	const stopFence = stopFenceFixture({
		terminalEpoch: `terminal-${index}`,
	});
	return agentFixture({
		id: `agent-${index}`,
		sessionId: `session-${index}`,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${index}`,
			workspaceId: `workspace-${index}`,
			backendProfileId: "local",
			stopFence,
		}),
	});
}

function summary(agent: Agent, lifecycle: "ready" | "exited" = "ready") {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1") throw new Error("test binding");
	return hmuxSessionSummaryFixture({
		sessionId: binding.sessionId,
		workspaceId: binding.workspaceId,
		lifecycle,
		health: lifecycle === "ready" ? "current_healthy" : "exited",
		terminalEpoch: binding.stopFence?.terminalEpoch ?? `terminal-${agent.id}`,
		stopFence: binding.stopFence,
	});
}

function census(sessions: HmuxSessionSummary[]): HmuxControlPlaneCensus {
	return {
		policy: {
			activation: "local_bundled_or_installed_current",
			signedReleaseFetch: "not_implemented",
			signedPackageInstall: "blocked_missing_trust_root",
		},
		sessions,
		protectedBuildIds: [],
	};
}

function stableStructured(
	agent: Agent,
	backendProfileId = "local",
): Extract<DureAgentRuntimeInspectResultV1, { state: "stable" }> {
	const routeAuthority = testDureBackendRouteAuthority(
		"backend-1",
		"generation-1",
		backendProfileId,
	);
	return {
		state: "stable",
		backend: routeAuthority.backend,
		backendProfileId,
		routeAuthority,
		agentId: agent.id,
		selectionRevision: 2,
		providerId: agent.provider,
		executionProfile: { kind: "provider_default" },
		providerConversationRef: "conversation-1",
		interactionProfile: "structured_protocol",
		interactionSessionId: "interaction-1",
		launchSelection: {
			model: null,
			effort: null,
			permissionMode: "default",
		},
	};
}

function stableNative(
	agent: Agent,
): Extract<
	DureAgentRuntimeInspectResultV1,
	{ state: "stable"; interactionProfile: "native_cli" }
> {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || !binding.stopFence) {
		throw new Error("test binding");
	}
	const routeAuthority = testDureBackendRouteAuthority(
		"backend-1",
		"generation-1",
		binding.backendProfileId ?? "local",
	);
	return {
		state: "stable",
		backend: routeAuthority.backend,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
		agentId: agent.id,
		selectionRevision: 1,
		providerId: agent.provider,
		executionProfile: { kind: "provider_default" },
		providerConversationRef: null,
		interactionProfile: "native_cli",
		sessionId: binding.sessionId,
		workspaceId: binding.workspaceId,
		launchIdempotencyKey: binding.createIdempotencyKey ?? null,
		stopFence: binding.stopFence,
		launchSelection: {
			model: null,
			effort: null,
			permissionMode: "default",
		},
	};
}

/** The local backend holds no runtime for the Agent. */
function unmanagedObservation(
	agent: Agent,
): Extract<DureAgentRuntimeInspectResultV1, { state: "unmanaged" }> {
	const routeAuthority = testDureBackendRouteAuthority(
		"backend-1",
		"generation-1",
	);
	return {
		state: "unmanaged",
		agentId: agent.id,
		backend: routeAuthority.backend,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
	};
}

function setAgents(
	agents: Agent[],
	projects: Project[] = [project()],
	sshHosts: SshHostConfig[] = [],
) {
	useStore.setState({
		agents,
		projects,
		sshHosts,
		agentActivity: {},
		sessionAgentRuntimeState: {},
		agentRuntimeLaunchPresentation: {},
		agentRuntimeRepair: {},
		sessionScheduleNotices: {},
	});
}

function harness() {
	let censusListener: ((value: HmuxControlPlaneCensus) => void) | undefined;
	const inspect = vi.fn();
	const projectRuntime = vi.fn();
	const projectAtRest = vi.fn();
	const warn = vi.fn();
	const convergeUnmanaged = vi.fn().mockResolvedValue(true);
	const runtime = installAgentRuntimeProjectionReconciliationRuntime({
		subscribeCensus: (listener) => {
			censusListener = listener;
			return () => {
				censusListener = undefined;
			};
		},
		snapshot: () => useStore.getState(),
		inspect,
		convergeUnmanaged,
		project: projectRuntime,
		projectAtRest,
		warn,
	});
	return {
		inspect,
		convergeUnmanaged,
		projectRuntime,
		projectAtRest,
		publish: (value: HmuxControlPlaneCensus) => censusListener?.(value),
		runtime,
		warn,
	};
}

afterEach(() => {
	vi.useRealTimers();
	vi.mocked(invoke).mockReset();
	setAgents([]);
});

it("adopts a completed successor for an unmanaged retired source at startup", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	const unmanaged = unmanagedObservation(agent);
	const { inspect, convergeUnmanaged, publish, runtime } = harness();
	inspect.mockResolvedValue(unmanaged);
	const target = { ...nativeAgent(2), id: agent.id };
	convergeUnmanaged.mockImplementation(async (_source, observed, isCurrent) => {
		expect(observed).toBe(unmanaged);
		expect(isCurrent()).toBe(true);
		setAgents([target]);
		return true;
	});

	publish(census([summary(agent, "exited"), summary(target)]));
	await vi.waitFor(() => expect(useStore.getState().agents[0]).toBe(target));
	expect(convergeUnmanaged).toHaveBeenCalledOnce();
	publish(census([summary(agent, "exited"), summary(target)]));
	await Promise.resolve();
	expect(convergeUnmanaged).toHaveBeenCalledOnce();
	runtime.stop();
});

it("rereads pending successor evidence on its schedule without caching it as absent", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, convergeUnmanaged, publish, runtime } = harness();
	inspect.mockResolvedValue(unmanagedObservation(agent));
	convergeUnmanaged.mockResolvedValue(false);
	const retired = census([summary(agent, "exited")]);

	publish(retired);
	await vi.advanceTimersByTimeAsync(0);
	expect(convergeUnmanaged).toHaveBeenCalledOnce();
	// Equal evidence during the wait joins the schedule instead of reading.
	publish(retired);
	await vi.advanceTimersByTimeAsync(0);
	expect(convergeUnmanaged).toHaveBeenCalledOnce();

	// The first read and its six rereads all find the successor pending.
	await vi.runAllTimersAsync();
	expect(convergeUnmanaged).toHaveBeenCalledTimes(7);

	// Hmux's next equal evidence asks again, and an adopted successor settles it.
	convergeUnmanaged.mockResolvedValue(true);
	publish(retired);
	await vi.advanceTimersByTimeAsync(0);
	expect(convergeUnmanaged).toHaveBeenCalledTimes(8);
	publish(retired);
	await vi.runAllTimersAsync();
	expect(convergeUnmanaged).toHaveBeenCalledTimes(8);
	runtime.stop();
});

it("revisits unavailable successor evidence without adding a timer or caching it as absent", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, convergeUnmanaged, publish, runtime, warn } = harness();
	inspect.mockResolvedValue(unmanagedObservation(agent));
	const unavailable = new Error("hmux_descriptor_unavailable");
	convergeUnmanaged.mockRejectedValueOnce(unavailable);
	const retired = census([summary(agent, "exited")]);

	publish(retired);
	await vi.runAllTimersAsync();
	expect(convergeUnmanaged).toHaveBeenCalledOnce();
	expect(warn).toHaveBeenCalledWith(unavailable);

	// Hmux's next equal evidence asks again, and an adopted successor settles it.
	publish(retired);
	await vi.advanceTimersByTimeAsync(0);
	expect(convergeUnmanaged).toHaveBeenCalledTimes(2);
	publish(retired);
	await vi.runAllTimersAsync();
	expect(convergeUnmanaged).toHaveBeenCalledTimes(2);
	runtime.stop();
});

it("reconciles concurrent agents without another agent overtaking an inspection retry", async () => {
	const agents = [nativeAgent(1), nativeAgent(2), nativeAgent(3)];
	setAgents(agents);
	const pending: (() => void)[] = [];
	vi.mocked(invoke).mockImplementation((_command, args) => {
		const { body } = args as { body: { agentId: string } };
		const envelope = agentRuntimeBackendEnvelope({ agentId: body.agentId });
		return new Promise((resolve) =>
			pending.push(() =>
				resolve({
					...envelope,
					result: {
						...envelope.result,
						state: "stable",
						projectionContext: agentRuntimeProjectionContext(body.agentId),
					},
				}),
			),
		);
	});
	const { inspect, projectRuntime, runtime, warn } = harness();
	inspect.mockImplementation(inspectAgentRuntimeProjection);
	const request = (agent: Agent) =>
		runtime.request({
			agentId: agent.id,
			evidence: "source-retired",
			origin: "hmux",
		});
	try {
		request(agents[0]);
		request(agents[1]);
		pending[1]();
		await vi.waitFor(() => expect(projectRuntime).toHaveBeenCalledOnce());
		pending[0]();
		await vi.waitFor(() =>
			expect(
				projectRuntime.mock.calls.length === 2 || pending.length === 3,
			).toBe(true),
		);
		const retry = pending[2];
		request(agents[2]);
		pending[pending.length - 1]();
		await vi.waitFor(() =>
			expect(projectRuntime).toHaveBeenCalledWith(
				agents[2].id,
				expect.objectContaining({ state: "stable" }),
			),
		);
		retry?.();
		await vi.waitFor(() =>
			expect(projectRuntime.mock.calls.length + warn.mock.calls.length).toBe(3),
		);

		expect(warn).not.toHaveBeenCalled();
		expect(projectRuntime).toHaveBeenCalledTimes(3);
		expect(invoke).toHaveBeenCalledTimes(3);
	} finally {
		runtime.stop();
	}
});

it("performs no backend reads for a healthy native pane population", () => {
	const agents = Array.from({ length: 32 }, (_, index) =>
		nativeAgent(index + 1),
	);
	setAgents(agents);
	const { inspect, publish, runtime } = harness();

	publish(census(agents.map((agent) => summary(agent))));

	expect(inspect).not.toHaveBeenCalled();
	runtime.stop();
});

it("single-flights duplicate retired-source evidence and projects one stable receipt", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	let resolve!: (value: DureAgentRuntimeInspectResultV1) => void;
	const pending = new Promise<DureAgentRuntimeInspectResultV1>((done) => {
		resolve = done;
	});
	const { inspect, projectRuntime, publish, runtime } = harness();
	inspect.mockReturnValue(pending);
	const retired = census([summary(agent, "exited")]);

	publish(retired);
	publish(retired);
	expect(inspect).toHaveBeenCalledOnce();
	resolve(stableStructured(agent));
	await vi.waitFor(() => expect(projectRuntime).toHaveBeenCalledOnce());
	publish(retired);
	expect(inspect).toHaveBeenCalledOnce();
	runtime.stop();
});

it("keeps a legitimately exited exact native source exited", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	useStore.setState({ agentActivity: { [agent.id]: "exited" } });
	const { inspect, projectRuntime, publish, runtime } = harness();
	inspect.mockResolvedValue({
		...stableNative(agent),
		// Revision-one checkpoint adoption predates launch metadata. The exact
		// persisted source supplies its already-known idempotency key.
		launchIdempotencyKey: null,
	});

	publish(census([summary(agent, "exited")]));
	await vi.advanceTimersByTimeAsync(0);
	expect(inspect).toHaveBeenCalledOnce();
	// Its bounded rereads find the same exact source.
	await vi.runAllTimersAsync();

	expect(projectRuntime).not.toHaveBeenCalled();
	expect(useStore.getState().agentActivity[agent.id]).toBe("exited");
	runtime.stop();
});

it.each(["exited", "absent"])(
	"recovers a missed rehost event from an %s source, including after projection restart",
	async (sourceState) => {
		const source = nativeAgent();
		const successor = { ...nativeAgent(2), id: source.id };
		const committed = stableNative(successor);
		const observation = census([
			...(sourceState === "exited" ? [summary(source, "exited")] : []),
			summary(successor),
		]);

		// Each installation starts from a stale persisted WebView projection.
		// Neither receives agent:managed-rehosted; only the native census and the
		// durable control-plane Stable receipt can advance its binding.
		for (let installation = 0; installation < 2; installation += 1) {
			setAgents([source]);
			const { inspect, projectRuntime, publish, runtime } = harness();
			inspect.mockResolvedValue(committed);
			projectRuntime.mockImplementation(projectAgentRuntimeTransition);
			try {
				publish(observation);
				publish(observation);
				await vi.waitFor(() =>
					expect(useStore.getState().agents[0].sessionId).toBe("session-2"),
				);
				expect(useStore.getState().agents[0].runtimeBinding).toMatchObject({
					sessionId: committed.sessionId,
					workspaceId: committed.workspaceId,
					stopFence: committed.stopFence,
				});
				publish(observation);
				expect(inspect).toHaveBeenCalledOnce();
				expect(projectRuntime).toHaveBeenCalledOnce();
			} finally {
				runtime.stop();
			}
		}
	},
);

it("re-inspects a handled retired source once another live session starts in its workspace", async () => {
	// A runtime wake from the CLI or another client starts the conversation on
	// a new root in the same runtime workspace without notifying this window.
	const agent = nativeAgent();
	const woken = agentFixture({
		id: agent.id,
		sessionId: "session-woken",
		runtimeBinding: managedBindingFixture({
			sessionId: "session-woken",
			workspaceId: "workspace-1",
			backendProfileId: "local",
			stopFence: stopFenceFixture({ terminalEpoch: "terminal-woken" }),
		}),
	});
	setAgents([agent]);
	const { inspect, projectRuntime, publish, runtime } = harness();
	projectRuntime.mockImplementation(projectAgentRuntimeTransition);
	inspect.mockResolvedValueOnce(stableNative(agent));

	publish(census([summary(agent, "exited")]));
	await vi.waitFor(() => expect(inspect).toHaveBeenCalledOnce());
	publish(census([summary(agent, "exited")]));
	expect(inspect).toHaveBeenCalledOnce();

	inspect.mockResolvedValueOnce(stableNative(woken));
	publish(census([summary(agent, "exited"), summary(woken)]));
	await vi.waitFor(() =>
		expect(useStore.getState().agents[0].sessionId).toBe("session-woken"),
	);
	expect(inspect).toHaveBeenCalledTimes(2);
	runtime.stop();
});

it("projects an authoritative native launch key that differs from the local source", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, projectRuntime, publish, runtime } = harness();
	inspect.mockResolvedValue({
		...stableNative(agent),
		launchIdempotencyKey: "create-replacement",
	});

	publish(census([summary(agent, "exited")]));
	await vi.waitFor(() => expect(projectRuntime).toHaveBeenCalledOnce());

	expect(projectRuntime).toHaveBeenCalledWith(
		agent.id,
		expect.objectContaining({
			interactionProfile: "native_cli",
			launchIdempotencyKey: "create-replacement",
		}),
	);
	runtime.stop();
});

it("does not inspect census absence during the positive spawn gap", () => {
	const agent = nativeAgent();
	setAgents([agent]);
	useStore.setState({ agentActivity: { [agent.id]: "connecting" } });
	const { inspect, publish, runtime } = harness();

	publish(census([]));

	expect(inspect).not.toHaveBeenCalled();
	runtime.stop();
});

it("replays newer evidence that arrives behind an older in-flight snapshot", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	let resolve!: (value: DureAgentRuntimeInspectResultV1) => void;
	const first = new Promise<DureAgentRuntimeInspectResultV1>((done) => {
		resolve = done;
	});
	const { inspect, projectRuntime, publish, runtime } = harness();
	inspect
		.mockReturnValueOnce(first)
		.mockResolvedValueOnce(stableStructured(agent));
	const retired = summary(agent, "exited");

	publish(census([retired]));
	publish(census([{ ...retired, outputSeq: "1" }]));
	resolve(unmanagedObservation(agent));

	await vi.waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
	await vi.waitFor(() => expect(projectRuntime).toHaveBeenCalledOnce());
	runtime.stop();
});

it("drops a delayed observation after the exact native source changes", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	let resolve!: (value: DureAgentRuntimeInspectResultV1) => void;
	const { inspect, projectRuntime, publish, runtime } = harness();
	inspect.mockReturnValue(
		new Promise<DureAgentRuntimeInspectResultV1>((done) => {
			resolve = done;
		}),
	);

	publish(census([summary(agent, "exited")]));
	setAgents([{ ...nativeAgent(2), id: agent.id }]);
	resolve(stableStructured(agent));
	await Promise.resolve();
	await Promise.resolve();

	expect(projectRuntime).not.toHaveBeenCalled();
	runtime.stop();
});

it("does not project an in-flight snapshot after the service stops", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	let resolve!: (value: DureAgentRuntimeInspectResultV1) => void;
	const { inspect, projectRuntime, publish, runtime, warn } = harness();
	inspect.mockReturnValue(
		new Promise<DureAgentRuntimeInspectResultV1>((done) => {
			resolve = done;
		}),
	);

	publish(census([summary(agent, "exited")]));
	runtime.stop();
	resolve(stableStructured(agent));
	await Promise.resolve();
	await Promise.resolve();

	expect(projectRuntime).not.toHaveBeenCalled();
	expect(warn).not.toHaveBeenCalled();
});

it("treats manifest and runtime-health exits as retired", async () => {
	const agents = [nativeAgent(1), nativeAgent(2)];
	setAgents(agents);
	const { inspect, publish, runtime } = harness();
	inspect.mockImplementation(async (source) => {
		const agent = agents.find((candidate) => candidate.id === source.agentId);
		if (!agent) throw new Error("test agent");
		return stableNative(agent);
	});

	publish(
		census([
			{ ...summary(agents[0]), manifestLifecycle: "exited" },
			{ ...summary(agents[1]), health: "exited" },
		]),
	);

	await vi.waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
	runtime.stop();
});

it("does not collapse distinct census generations into one handled hint", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, publish, runtime } = harness();
	inspect.mockResolvedValue(unmanagedObservation(agent));
	const firstFence = stopFenceFixture({ runnerInstance: "replacement-1" });
	const secondFence = stopFenceFixture({ runnerInstance: "replacement-2" });

	publish(
		census([
			{
				...summary(agent),
				terminalEpoch: firstFence.terminalEpoch,
				stopFence: firstFence,
			},
		]),
	);
	await vi.waitFor(() => expect(inspect).toHaveBeenCalledOnce());
	publish(
		census([
			{
				...summary(agent),
				terminalEpoch: secondFence.terminalEpoch,
				stopFence: secondFence,
			},
		]),
	);

	await vi.waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
	runtime.stop();
});

it("retries equal evidence after transport failure instead of caching it", async () => {
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, publish, runtime, warn } = harness();
	inspect.mockRejectedValue(new Error("transport unavailable"));
	const retired = census([summary(agent, "exited")]);

	publish(retired);
	await vi.waitFor(() => expect(warn).toHaveBeenCalledOnce());
	publish(retired);
	await vi.waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
	runtime.stop();
});

it("bounds a backend that remains transitioning", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const routeAuthority = testDureBackendRouteAuthority(
		"backend-1",
		"generation-1",
	);
	const { inspect, projectRuntime, runtime } = harness();
	inspect.mockResolvedValue({
		state: "transitioning",
		agentId: agent.id,
		operationId: "operation-1",
		stage: "source_stopped",
		journalRevision: 2,
		targetInteractionProfile: "structured_protocol",
		targetExecutionProfile: { kind: "provider_default" },
		backend: routeAuthority.backend,
		backendProfileId: "local",
		routeAuthority,
	});

	runtime.request({
		agentId: agent.id,
		evidence: "source-retired",
		origin: "hmux",
	});
	await vi.runAllTimersAsync();

	// Eight inspections per read: the first read and its six rereads.
	expect(inspect).toHaveBeenCalledTimes(8 * 7);
	expect(projectRuntime).not.toHaveBeenCalled();

	// A backend that never settled leaves the evidence unhandled.
	runtime.request({
		agentId: agent.id,
		evidence: "source-retired",
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(0);
	expect(inspect).toHaveBeenCalledTimes(8 * 7 + 1);
	runtime.stop();
});

// A CLI rehost stops the source Host, launches the replacement, and only then
// publishes the new binding. This window's first read can land in between.
it("adopts a successor published after an early read still named the retired source", async () => {
	vi.useFakeTimers();
	const source = nativeAgent();
	const successor = { ...nativeAgent(2), id: source.id };
	setAgents([source]);
	const { inspect, projectRuntime, runtime } = harness();
	projectRuntime.mockImplementation(projectAgentRuntimeTransition);
	inspect
		.mockResolvedValueOnce(stableNative(source))
		.mockResolvedValueOnce(stableNative(source))
		.mockResolvedValue(stableNative(successor));

	runtime.request({
		agentId: source.id,
		evidence: "semantic_source_retired",
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(0);
	expect(inspect).toHaveBeenCalledOnce();
	expect(projectRuntime).not.toHaveBeenCalled();

	await vi.advanceTimersByTimeAsync(1_000);
	expect(inspect).toHaveBeenCalledTimes(2);
	expect(projectRuntime).not.toHaveBeenCalled();

	await vi.advanceTimersByTimeAsync(2_000);
	expect(inspect).toHaveBeenCalledTimes(3);
	expect(useStore.getState().agents[0]).toMatchObject({
		sessionId: "session-2",
		runtimeBinding: { sessionId: "session-2", workspaceId: "workspace-2" },
	});

	await vi.runAllTimersAsync();
	expect(inspect).toHaveBeenCalledTimes(3);
	expect(projectRuntime).toHaveBeenCalledOnce();
	runtime.stop();
});

it("shows a journaled restart until an announcement, without polling it", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, projectAtRest, runtime } = harness();
	projectAtRest.mockImplementation(projectAgentRuntimeAtRest);
	const pendingNativeRehost = { state: "applying", operationId: "held-1" };
	inspect.mockResolvedValue({ ...stableNative(agent), pendingNativeRehost });
	runtime.request({ agentId: agent.id, evidence: "retired", origin: "hmux" });
	await vi.runAllTimersAsync();
	const shown = () => useStore.getState().agentRuntimeLaunchPresentation[agent.id]?.pendingNativeRehost;
	expect(shown()).toEqual(pendingNativeRehost);
	expect(inspect).toHaveBeenCalledOnce();

	inspect.mockResolvedValue(stableNative(agent));
	runtime.request({ agentId: agent.id, evidence: "refused", origin: "backend" });
	await vi.runAllTimersAsync();
	expect(shown()).toBeUndefined();
	expect(inspect).toHaveBeenCalledTimes(2);
	runtime.stop();
});

it.each([undefined, { state: "unavailable" }])("records an unchanged answer with restart %j as handled only after its bounded rereads", async (pendingNativeRehost) => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, projectRuntime, runtime } = harness();
	inspect.mockResolvedValue({ ...stableNative(agent), pendingNativeRehost });

	runtime.request({
		agentId: agent.id,
		evidence: "semantic_runtime_exited",
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(0);
	runtime.request({
		agentId: agent.id,
		evidence: "semantic_runtime_exited",
		origin: "hmux",
	});
	expect(inspect).toHaveBeenCalledOnce();

	// One read, then rereads after 1, 2, 4, 8, 15 and 30 s: about 60 s.
	await vi.advanceTimersByTimeAsync(59_999);
	expect(inspect).toHaveBeenCalledTimes(6);
	await vi.advanceTimersByTimeAsync(1);
	expect(inspect).toHaveBeenCalledTimes(7);
	await vi.runAllTimersAsync();
	expect(inspect).toHaveBeenCalledTimes(7);

	runtime.request({
		agentId: agent.id,
		evidence: "semantic_runtime_exited",
		origin: "hmux",
	});
	await vi.runAllTimersAsync();
	expect(inspect).toHaveBeenCalledTimes(7);
	expect(projectRuntime).not.toHaveBeenCalled();
	runtime.stop();
});

it("projects a Chat account change only on the computer that announced it", async () => {
	vi.useFakeTimers();
	const chat = agentFixture({
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
		credentialId: "previous",
	});
	const other = agentFixture({
		id: chat.id,
		runtimeBinding: managedBindingFixture({ backendProfileId: "other" }),
	});
	setAgents([other, chat]);
	const { inspect, projectRuntime, runtime } = harness();
	projectRuntime.mockImplementation(projectAgentRuntimeTransition);
	inspect.mockResolvedValue(stableStructured(chat));
	runtime.request({
		agentId: chat.id,
		backendProfileId: "local",
		evidence: "changed-account",
		origin: "backend",
	});
	await vi.runAllTimersAsync();
	expect(inspect).toHaveBeenCalledExactlyOnceWith(
		expect.objectContaining({ agentId: chat.id, backendProfileId: "local" }),
	);
	const [unchanged, updated] = useStore.getState().agents;
	expect(unchanged).toBe(other);
	expect(updated?.executionProfile).toEqual({ kind: "provider_default" });
	expect(updated?.credentialId).toBeUndefined();
	expect(updated?.interactionProfile).toEqual(chat.interactionProfile);
	runtime.stop();
});

it("shows, replaces and clears a holder on backend announcements while Chat is still waiting", async () => {
	vi.useFakeTimers();
	const chat = agentFixture({
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
	});
	setAgents([chat]);
	const { routeAuthority, backend, backendProfileId } = stableStructured(chat);
	const wake = {
		agentId: chat.id, backendProfileId, backend, routeAuthority,
		state: "transitioning", operationId: "wake-1", stage: "source_stopped",
		journalRevision: 3, targetInteractionProfile: "structured_protocol",
		targetExecutionProfile: { kind: "provider_default" },
	};
	const notice = (conversationHolderSessionId: string) => ({
		operationId: wake.operationId, routeAuthority, conversationHolderSessionId,
	});
	const { inspect, projectRuntime, runtime } = harness();
	const announce = async (evidence: string) => {
		runtime.request({ agentId: chat.id, backendProfileId, evidence, origin: "backend" });
		await vi.runAllTimersAsync();
	};
	inspect.mockResolvedValue({ ...wake, conversationHolderSessionId: "holder-1" });
	await announce("first-holder");
	expect(useStore.getState().agentRuntimeRepair[chat.id]).toEqual(notice("holder-1"));
	inspect.mockResolvedValue({ ...wake, conversationHolderSessionId: "holder-2" });
	await announce("changed-holder");
	expect(useStore.getState().agentRuntimeRepair[chat.id]).toEqual(notice("holder-2"));
	// An earlier read ending after the pane saw a new holder cannot clear it.
	inspect.mockImplementationOnce(async () => {
		useStore.getState().setAgentRuntimeRepair(chat.id, notice("holder-3"));
		return { ...wake, state: "dormant" };
	});
	await announce("stale-read");
	expect(useStore.getState().agentRuntimeRepair[chat.id]).toEqual(notice("holder-3"));
	inspect.mockResolvedValue(wake);
	await announce("released");
	expect(useStore.getState().agentRuntimeRepair[chat.id]).toBeUndefined();
	expect(projectRuntime).not.toHaveBeenCalled();
	runtime.stop();
});

it("settles a backend announcement with one read", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, projectRuntime, runtime } = harness();
	inspect.mockResolvedValue(stableNative(agent));
	const announced = {
		agentId: agent.id,
		evidence: "backend_runtime_changed:1",
		origin: "backend",
	} as const;

	// The window already shows what the backend committed (its own change).
	runtime.request(announced);
	await vi.runAllTimersAsync();
	expect(inspect).toHaveBeenCalledOnce();
	runtime.request(announced);
	await vi.runAllTimersAsync();
	expect(inspect).toHaveBeenCalledOnce();
	expect(projectRuntime).not.toHaveBeenCalled();
	runtime.stop();
});

it("shows on the agent's record the change its backend keeps for its rest, and takes it off once the agent is closed (#3902)", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, projectAtRest, projectRuntime, runtime } = harness();
	const kept = {
		changeId: "change-1",
		askedRevision: 1,
		choice: { model: { id: "opus" } },
		askedAtMs: 1,
		deadlineMs: 2,
	};
	const stable = stableNative(agent);
	inspect.mockResolvedValue({ ...stable, atRest: kept });
	runtime.request({
		agentId: agent.id,
		evidence: "backend_runtime_changed:1",
		origin: "backend",
	});
	await vi.runAllTimersAsync();
	// With what the agent runs with: the change is drawn over it.
	expect(projectAtRest).toHaveBeenCalledExactlyOnceWith(
		agent.id,
		kept,
		"local",
		expect.objectContaining({
			selectionRevision: stable.selectionRevision,
			launchSelection: stable.launchSelection,
		}),
	);
	// The read changed nothing else this window shows.
	expect(projectRuntime).not.toHaveBeenCalled();

	// A stop and a removal delete the change that waited.
	inspect.mockResolvedValue({
		state: "closed",
		agentId: agent.id,
		operationId: "stop-1",
		stage: "source_stopped",
		backend: stable.backend,
		backendProfileId: stable.backendProfileId,
		routeAuthority: stable.routeAuthority,
	});
	runtime.request({
		agentId: agent.id,
		evidence: "backend_runtime_changed:2",
		origin: "backend",
	});
	await vi.runAllTimersAsync();
	expect(projectAtRest).toHaveBeenLastCalledWith(agent.id, undefined, "local");
	runtime.stop();
});

it("adopts a CLI rehost at once when the backend announces it during a reread", async () => {
	vi.useFakeTimers();
	const source = nativeAgent();
	const successor = { ...nativeAgent(2), id: source.id };
	setAgents([source]);
	const { inspect, projectRuntime, runtime } = harness();
	projectRuntime.mockImplementation(projectAgentRuntimeTransition);
	inspect
		.mockResolvedValueOnce(stableNative(source))
		.mockResolvedValue(stableNative(successor));

	// Hmux sees the source exit before the CLI publishes its successor.
	runtime.request({
		agentId: source.id,
		evidence: "semantic_runtime_exited",
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(0);
	expect(inspect).toHaveBeenCalledOnce();

	runtime.request({
		agentId: source.id,
		evidence: "backend_runtime_changed:1",
		origin: "backend",
	});
	await vi.advanceTimersByTimeAsync(0);
	expect(inspect).toHaveBeenCalledTimes(2);
	expect(useStore.getState().agents[0]).toMatchObject({
		sessionId: "session-2",
		runtimeBinding: { sessionId: "session-2" },
	});
	await vi.runAllTimersAsync();
	expect(inspect).toHaveBeenCalledTimes(2);
	runtime.stop();
});

it("reads new evidence at once instead of waiting out a reread", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, runtime } = harness();
	inspect.mockResolvedValue(stableNative(agent));

	runtime.request({
		agentId: agent.id,
		evidence: "semantic_runtime_exited",
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(0);
	runtime.request({
		agentId: agent.id,
		evidence: "semantic_source_retired",
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(0);
	expect(inspect).toHaveBeenCalledTimes(2);

	// The newer evidence owns the one schedule; the older reread is gone.
	await vi.advanceTimersByTimeAsync(999);
	expect(inspect).toHaveBeenCalledTimes(2);
	await vi.advanceTimersByTimeAsync(1);
	expect(inspect).toHaveBeenCalledTimes(3);
	runtime.stop();
});

it.each([
	[
		"the source changes",
		() => setAgents([{ ...nativeAgent(2), id: "agent-1" }]),
	],
	["the Agent goes away", () => setAgents([])],
	["the service stops", undefined],
])("drops a waiting reread when %s", async (_case, change) => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	setAgents([agent]);
	const { inspect, runtime } = harness();
	inspect.mockResolvedValue(stableNative(agent));

	runtime.request({
		agentId: agent.id,
		evidence: "semantic_source_retired",
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(0);
	expect(inspect).toHaveBeenCalledOnce();
	if (change) change();
	else runtime.stop();
	await vi.runAllTimersAsync();

	expect(inspect).toHaveBeenCalledOnce();
	runtime.stop();
});

it("accepts an SSH semantic hint without treating the local census as SSH authority", async () => {
	const remoteAgent = agentFixture({
		id: "agent-remote",
		projectId: "project-remote",
		sessionId: "session-remote",
		sessionKind: "ssh",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "ssh-profile",
			sessionId: "session-remote",
			workspaceId: "workspace-remote",
			createIdempotencyKey: "create-remote",
			commandBridgeNonce: "bridge-remote",
			backendProfileId: "ssh-profile",
			stopFence: stopFenceFixture(),
		},
	});
	setAgents(
		[remoteAgent],
		[
			{
				id: "project-remote",
				name: "Remote",
				path: "/repo",
				kind: "ssh",
				sshHostId: "ssh-profile",
				isRepo: true,
			},
		],
		[
			{
				id: "ssh-profile",
				name: "Remote",
				host: "backend.example.test",
				port: 22,
				user: "dure",
				auth: "auto",
			},
		],
	);
	const { inspect, projectRuntime, publish, runtime } = harness();
	inspect.mockResolvedValue(stableStructured(remoteAgent, "ssh-profile"));

	publish(census([]));
	expect(inspect).not.toHaveBeenCalled();
	runtime.request({
		agentId: remoteAgent.id,
		evidence: "semantic_runtime_exited:terminal-remote:2",
		origin: "hmux",
	});
	await vi.waitFor(() => expect(projectRuntime).toHaveBeenCalledOnce());
	expect(inspect).toHaveBeenCalledWith({
		agentId: remoteAgent.id,
		backendProfileId: "ssh-profile",
		key: expect.any(String),
	});
	runtime.stop();
});

it("rejects an SSH snapshot whose exact backend target was remapped", async () => {
	const remoteAgent = agentFixture({
		id: "agent-remote",
		projectId: "project-remote",
		sessionId: "session-remote",
		sessionKind: "ssh",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "ssh-profile",
			sessionId: "session-remote",
			workspaceId: "workspace-remote",
			createIdempotencyKey: "create-remote",
			commandBridgeNonce: "bridge-remote",
			backendProfileId: "ssh-profile",
			stopFence: stopFenceFixture(),
		},
	});
	setAgents(
		[remoteAgent],
		[
			{
				id: "project-remote",
				name: "Remote",
				path: "/repo",
				kind: "ssh",
				sshHostId: "ssh-profile",
				isRepo: true,
			},
		],
		[
			{
				id: "ssh-profile",
				name: "Remote",
				host: "expected.example.test",
				port: 22,
				user: "dure",
				auth: "auto",
			},
		],
	);
	const { inspect, projectRuntime, runtime, warn } = harness();
	inspect.mockResolvedValue(stableStructured(remoteAgent, "ssh-profile"));

	runtime.request({
		agentId: remoteAgent.id,
		evidence: "source-retired",
		origin: "hmux",
	});
	await vi.waitFor(() => expect(warn).toHaveBeenCalledOnce());
	expect(projectRuntime).not.toHaveBeenCalled();
	runtime.stop();
});

it("refreshes a schedule warning's route after reconnect without losing a namesake's warning", async () => {
	vi.useFakeTimers();
	const agent = nativeAgent();
	const other = {
		...agent,
		sessionId: "other-session",
		runtimeBinding: managedBindingFixture({ sessionId: "other-session", backendProfileId: "other", stopFence: stopFenceFixture() }),
	};
	setAgents([agent, other]);
	const scheduleNotice = { state: "failed", revision: 2 } as const;
	const local = { ...stableNative(agent), scheduleNotice };
	projectAgentRuntimeTransition(agent.id, local);
	projectAgentRuntimeTransition(other.id, { ...stableNative(other), scheduleNotice });
	const notices = () => useStore.getState().sessionScheduleNotices;
	expect(notices()[agent.sessionId].local.revision).toBe(2);
	expect(notices()[other.sessionId].other.revision).toBe(2);

	const { inspect, projectRuntime, runtime } = harness();
	projectRuntime.mockImplementation(projectAgentRuntimeTransition);
	const routeAuthority = testDureBackendRouteAuthority("backend-1", "generation-2");
	inspect.mockResolvedValue({ ...local, backend: routeAuthority.backend, routeAuthority });
	runtime.request({ agentId: agent.id, backendProfileId: "local", origin: "backend", evidence: "resync" });
	await vi.runAllTimersAsync();
	expect(notices()[agent.sessionId].local.routeAuthority).toEqual(routeAuthority);
	expect(notices()[other.sessionId].other.routeAuthority.profileId).toBe("other");
	const cleaned = omitRemovedAgentRecords(useStore.getState(), new Set([other.id]), new Set([other.sessionId]));
	expect(cleaned.sessionScheduleNotices[agent.sessionId].local.revision).toBe(2);
	expect(cleaned.sessionScheduleNotices[other.sessionId]).toBeUndefined();
	runtime.stop();
});
