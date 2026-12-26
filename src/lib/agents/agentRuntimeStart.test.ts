import { beforeEach, describe, expect, it, vi } from "vitest";

const backend = vi.hoisted(() => ({
	createClient: vi.fn(),
	inspect: vi.fn(),
	wake: vi.fn(),
	transition: vi.fn(),
	project: vi.fn(),
	resumeRepair: vi.fn(),
	refreshRepair: vi.fn(),
}));
// The Agent's backend and the store's projection of its answer; the runtime
// transition between them is the real one.
vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => ({
	...(await original<object>()),
	createDureAgentRuntimeClient: (options?: { profileId?: string }) => {
		backend.createClient(options);
		return {
			inspect: backend.inspect,
			inspectExact: backend.inspect,
			wake: backend.wake,
			transition: backend.transition,
		};
	},
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()),
	resolveSelectedDureBackendRouteAuthority: async () => routeAuthority,
}));
vi.mock("@/lib/sessions/managed/managedAgentRehostConvergence", () => ({
	convergeManagedAgentRehost: async () => null,
}));
vi.mock("@/lib/agents/agentRuntimeStoreProjector", () => ({
	projectAgentRuntimeTransition: backend.project,
}));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", async (original) => ({
	...(await original<object>()),
	resumeAgentRuntimeRepair: backend.resumeRepair,
	refreshAgentRuntimeRepair: backend.refreshRepair,
}));

import {
	startEndedAgentRuntime,
	startStoppedAgentRuntime,
} from "@/lib/agents/agentRuntimeStart";
import type {
	DureAgentRuntimeProjectionInspectResultV1,
	DureAgentRuntimeTransitionResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { agentRuntimeProjectionContext } from "@/test/dureAgentRuntimeFixtures";

type Observed = DureAgentRuntimeProjectionInspectResultV1;
const routeAuthority = testDureBackendRouteAuthority("backend", "one", "local");
const observed = {
	agentId: "agent-1",
	backend: routeAuthority.backend,
	backendProfileId: "local",
	routeAuthority,
};
/** As the backend reads an Agent after About's Stop or `dure stop --keep`. */
const STOPPED: Extract<Observed, { state: "closed" }> = {
	...observed,
	state: "closed",
	operationId: "close-1",
	stage: "stopped",
	closedBy: "runtime_stop",
	providerConversationRef: "conversation-1",
	source: {
		selectionRevision: 4,
		interactionProfile: "structured_protocol",
		launchSelection: { model: null, effort: null, permissionMode: "default" },
	},
};
const RESTARTED = {
	...observed,
	interactionProfile: "structured_protocol",
	executionProfile: { kind: "provider_default" },
	providerConversationRef: "conversation-1",
	selectionRevision: 5,
} as DureAgentRuntimeTransitionResultV1;
const RUNNING = { ...RESTARTED, state: "stable" } as unknown as Observed;
/** As the backend reads one it hibernated. */
const DORMANT = {
	...observed,
	state: "dormant",
	stage: "source_stopped",
	operationId: "hibernate-1",
	journalRevision: 3,
} as unknown as Observed;
/** As the backend reads one whose change did not start. */
const PARKED = {
	...observed,
	state: "repair_required",
	operationId: "switch-1",
	failureKind: "launch_failed",
	providerCode: "exit_1",
	targetExecutionProfile: { kind: "provider_default" },
} as unknown as Observed;

const CHAT = agentFixture({
	conversationId: "conversation-1",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-1",
	},
});

beforeEach(() => {
	vi.resetAllMocks();
	backend.refreshRepair.mockResolvedValue(undefined);
	useStore.setState({
		agents: [CHAT],
		projects: [
			{
				id: "project-1",
				name: "Project",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
	});
});

describe("startStoppedAgentRuntime", () => {
	it("restarts an Agent its person stopped as the successor of that stop, fenced to what it read (#3631)", async () => {
		backend.inspect.mockResolvedValue(STOPPED);
		backend.transition.mockResolvedValue(RESTARTED);
		await expect(startStoppedAgentRuntime("agent-1", "local")).resolves.toBe(
			true,
		);
		expect(backend.createClient).toHaveBeenCalledWith({ profileId: "local" });
		expect(backend.transition).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
				expectedSourceRevision: 4,
				routeAuthority,
			}),
		);
		expect(backend.project).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			expect.objectContaining({ selectionRevision: 5 }),
			"local",
		);
		expect(backend.refreshRepair).not.toHaveBeenCalled();
	});

	it("restarts a Chat that works in no project of this window, through the backend the window selected", async () => {
		// Work's New without a folder: the Agent's own ID stands for its project.
		useStore.setState({
			agents: [{ ...CHAT, projectId: "agent-1" }],
			projects: [],
		});
		const context = agentRuntimeProjectionContext("agent-1", "codex");
		const projectionContext = {
			...context,
			workspace: { ...context.workspace, projectId: "agent-1" },
			project: { ...context.project, projectId: "agent-1" },
		};
		backend.inspect.mockResolvedValue({ ...STOPPED, projectionContext });
		backend.transition.mockResolvedValue({ ...RESTARTED, projectionContext });
		await expect(startStoppedAgentRuntime("agent-1", "local")).resolves.toBe(
			true,
		);
		expect(backend.transition).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
				expectedSourceRevision: 4,
				routeAuthority,
			}),
		);
	});

	it("wakes a hibernated Agent where it stopped, and the store follows the runtime it commits", async () => {
		backend.inspect.mockResolvedValue(DORMANT);
		backend.wake.mockResolvedValue(RUNNING);
		await expect(startStoppedAgentRuntime("agent-1", "local")).resolves.toBe(
			true,
		);
		expect(backend.wake).toHaveBeenCalledExactlyOnceWith(DORMANT);
		expect(backend.project).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			RUNNING,
			"local",
		);
		expect(backend.transition).not.toHaveBeenCalled();
	});

	it("restarts one whose change is parked for repair as its own Resume does", async () => {
		backend.inspect.mockResolvedValue(PARKED);
		await expect(startStoppedAgentRuntime("agent-1", "local")).resolves.toBe(
			true,
		);
		expect(backend.resumeRepair).toHaveBeenCalledExactlyOnceWith("agent-1", {
			operationId: "switch-1",
			failureKind: "launch_failed",
			providerCode: "exit_1",
			account: null,
			routeAuthority,
		});
		expect(backend.transition).not.toHaveBeenCalled();
	});

	it.each<[string, () => Promise<Observed>]>([
		["runs", async () => RUNNING],
		[
			"is changing",
			async () =>
				({ ...observed, state: "transitioning", stage: "admitted" }) as never,
		],
		["is still being stopped", async () => ({ ...STOPPED, stage: "admitted" })],
		["was removed", async () => ({ ...STOPPED, closedBy: "agent_removal" })],
		[
			"was stopped on a backend that names no source to restart",
			async () => ({ ...STOPPED, source: undefined }),
		],
		[
			"is not managed by its backend",
			async () => ({ ...observed, state: "unmanaged" }) as never,
		],
		["cannot be read", () => Promise.reject(new Error("unreachable"))],
	])("starts nothing for an Agent that %s", async (_name, inspect) => {
		backend.inspect.mockImplementation(inspect);
		await expect(startStoppedAgentRuntime("agent-1", "local")).resolves.toBe(
			false,
		);
		expect(backend.transition).not.toHaveBeenCalled();
		expect(backend.wake).not.toHaveBeenCalled();
		expect(backend.resumeRepair).not.toHaveBeenCalled();
	});

	it("rejects with what a parked repair's Resume was refused, which that Resume records itself", async () => {
		const refused = new Error("agent_runtime_repair_required");
		backend.inspect.mockResolvedValue(PARKED);
		backend.resumeRepair.mockRejectedValue(refused);
		await expect(startStoppedAgentRuntime("agent-1", "local")).rejects.toBe(
			refused,
		);
		expect(backend.refreshRepair).not.toHaveBeenCalled();
	});

	it("records what a wake that failed left parked, and rejects with its refusal", async () => {
		const refused = new Error("agent_runtime_repair_required");
		backend.inspect.mockResolvedValue(DORMANT);
		backend.wake.mockRejectedValue(refused);
		// A reading that fails too leaves the wake's own refusal standing.
		backend.refreshRepair.mockRejectedValue(new Error("unreachable"));
		await expect(startStoppedAgentRuntime("agent-1", "local")).rejects.toBe(
			refused,
		);
		expect(backend.refreshRepair).toHaveBeenCalledExactlyOnceWith("agent-1");
		expect(backend.project).not.toHaveBeenCalled();
	});

	it("sends nothing when the runtime was restarted elsewhere since it was read as stopped", async () => {
		backend.inspect.mockResolvedValueOnce(STOPPED).mockResolvedValue({
			...STOPPED,
			operationId: "close-2",
			source: { ...STOPPED.source, selectionRevision: 6 },
		});
		await expect(startStoppedAgentRuntime("agent-1", "local")).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(backend.transition).not.toHaveBeenCalled();
		expect(backend.project).not.toHaveBeenCalled();
		expect(backend.refreshRepair).toHaveBeenCalledExactlyOnceWith("agent-1");
	});
});

describe("startEndedAgentRuntime", () => {
	const TERMINAL = {
		...observed,
		state: "stable",
		interactionProfile: "native_cli",
		sessionId: "session-1",
		executionProfile: { kind: "provider_default" },
		providerConversationRef: "conversation-1",
		selectionRevision: 4,
	} as unknown as Observed;
	const start = () =>
		startEndedAgentRuntime("agent-1", "local", "session-1", "conversation-1");

	it("asks the backend to start it again only if it ended", async () => {
		backend.inspect.mockResolvedValue(TERMINAL);
		backend.transition.mockResolvedValue({
			...RESTARTED,
			interactionProfile: "native_cli",
		});
		await start();
		expect(backend.transition).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				targetInteractionProfile: "native_cli",
				sourceStopPolicy: "preserve",
				onlyIfEnded: true,
				expectedSourceRevision: 4,
			}),
		);
		expect(backend.project).toHaveBeenCalledOnce();
	});

	it("shows the session the backend already runs in its place", async () => {
		const other = { ...TERMINAL, sessionId: "session-2" } as Observed;
		backend.inspect.mockResolvedValue(other);
		await start();
		expect(backend.transition).not.toHaveBeenCalled();
		expect(backend.project).toHaveBeenCalledExactlyOnceWith("agent-1", other, "local");
	});

	it("wakes one the backend hibernated", async () => {
		backend.inspect.mockResolvedValue(DORMANT);
		backend.wake.mockResolvedValue(RUNNING);
		await start();
		expect(backend.wake).toHaveBeenCalledOnce();
		expect(backend.transition).not.toHaveBeenCalled();
	});

	it("says that the end isn't confirmed when the backend finds it running", async () => {
		backend.inspect.mockResolvedValue(TERMINAL);
		backend.transition.mockRejectedValue(
			new DureBackendRequestError(
				"agent_runtime_source_not_ended",
				"refused",
				{} as never,
			),
		);
		await expect(start()).rejects.toThrow(
			"managed_exited_conversation_recovery_required",
		);
		expect(backend.project).not.toHaveBeenCalled();
	});

	it("rejects with why the backend can't be read", async () => {
		backend.inspect.mockRejectedValue(new Error("unreachable"));
		await expect(start()).rejects.toThrow("unreachable");
		expect(backend.transition).not.toHaveBeenCalled();
	});
});
