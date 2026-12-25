// A Model pick in About for a working agent, through the real launch selection
// change and the real queue: only the backend's answer and the read of the
// running session are stood in (#3902).
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
	AgentRuntimeTransitionObserver,
	AgentRuntimeTransitionRequest,
} from "@/lib/agents/agentRuntimeTransitionAction";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	aboutKeptChange,
	resolveAboutLaunchFacts,
	updateAgentLaunchSelection,
} from "@/lib/work/workSideAbout";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import type { Project } from "@/types";

const mocks = vi.hoisted(() => ({ transition: vi.fn(), inspect: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/agents/agentRuntimeTransitionAction")
	>()),
	transitionAgentRuntime: mocks.transition,
}));
vi.mock("@/lib/sessions/managed/managedAgentRehost", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/sessions/managed/managedAgentRehost")
	>()),
	inspectManagedAgentCredentialSwitch: mocks.inspect,
}));

const project: Project = {
	id: "project-1",
	name: "dure",
	kind: "local",
	path: "/repo",
	isRepo: true,
};
const binding = managedBindingFixture({ backendProfileId: "local" });
const working = managedAgentFixture({
	id: "agent-a",
	provider: "claude",
	conversationId: "conversation-1",
	runtimeBinding: binding,
});
const running = {
	model: "claude-opus-4-6",
	effort: "high",
	permissionMode: "default" as const,
};
const kept = () => aboutKeptChange(useStore.getState().agents[0]);
const pick = (field: "model" | "effort", value: string) =>
	updateAgentLaunchSelection("agent-a", field, value, {
		backendProfileId: "local",
	});

beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({
		projects: [project],
		agents: [working],
		accounts: [],
		sessionAgentRuntimeState: {
			[binding.sessionId]: {
				terminalEpoch: "terminal-1",
				revision: "12",
				observedThroughOutputSeq: "20",
				lifecycle: "running",
				activity: "working",
				attention: "none",
				source: "provider_event",
				turnCompletedCount: "7",
			},
		},
	});
	mocks.inspect.mockResolvedValue({
		agentId: "agent-a",
		agentName: working.name,
		projectId: project.id,
		providerId: "claude",
		sourceBinding: binding,
		sourceCredentialId: null,
		sourceConversationId: "conversation-1",
		targetCredentialId: null,
		targetAccount: undefined,
		conversationId: "conversation-1",
		cwd: working.worktreePath,
		desktopId: "desktop-1",
		panelId: "agent:agent-a",
		permissionMode: "default",
		terminalEnvironment: {},
	});
	// The backend refuses a working agent's change before it admits it.
	mocks.transition.mockImplementation(
		async (
			input: AgentRuntimeTransitionRequest,
			observer: AgentRuntimeTransitionObserver,
		) => {
			observer.onSourceProjection?.({ selectionRevision: 7 } as never);
			input.targetLaunchSelectionUpdate?.(running);
			throw new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError("agent_runtime_source_busy", "busy", {
					kind: "operation",
					disposition: "terminal",
				}),
				7,
			);
		},
	);
});

describe("About's Model and Effort for a working agent on this computer", () => {
	it("keeps the pick for when the agent rests instead of refusing it, and builds the next pick on it", async () => {
		expect(await pick("model", "claude-sonnet-4-6")).toEqual({});
		expect(kept()).toMatchObject({
			selection: { ...running, model: "claude-sonnet-4-6" },
			error: undefined,
		});
		const facts = resolveAboutLaunchFacts({
			provider: "claude",
			selection: running,
			kept: kept()?.selection,
			editable: true,
		});
		expect(facts.model).toMatchObject({
			checkedValue: "claude-sonnet-4-6",
			kept: true,
		});
		expect(facts.effort?.kept).toBeUndefined();

		expect(await pick("effort", "low")).toEqual({});
		expect(kept()?.selection).toEqual({
			model: "claude-sonnet-4-6",
			effort: "low",
			permissionMode: "default",
		});
	});
});
