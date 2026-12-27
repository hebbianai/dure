import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { DeferredCredentialSwitchIntentV1 } from "@/types";
import {
	pendingLaunchSelectionChange,
	requestAgentLaunchSelectionChange,
} from "./agentRuntimeLaunchSelectionChange";
import type {
	AgentRuntimeAtRestRequest,
	AgentRuntimeTransitionObserver,
} from "./agentRuntimeTransitionAction";

const mocks = vi.hoisted(() => ({ atRest: vi.fn() }));
vi.mock("./agentRuntimeTransitionAction", () => ({
	transitionAgentRuntimeAtRest: mocks.atRest,
}));

const selection = {
	model: "gpt-6-astra",
	effort: "high",
	permissionMode: "default" as const,
};
const kept = (
	choice: AgentRuntimeAtRestV1["choice"],
	cause?: string,
): AgentRuntimeAtRestV1 => ({
	changeId: "change-1",
	askedRevision: 7,
	choice,
	askedAtMs: 1_000,
	deadlineMs: 2_000,
	...(cause !== undefined && { cause }),
});

/** The one request, as the agent's backend answers it. `base` is what the
 * agent runs with under what already waits. */
function backend(
	answer: "applies" | "waits",
	base: DureAgentRuntimeLaunchSelectionV1 = selection,
) {
	mocks.atRest.mockImplementation(
		async (
			input: AgentRuntimeAtRestRequest,
			observer: AgentRuntimeTransitionObserver,
		) => {
			observer.onSourceProjection?.({ selectionRevision: 7 } as never);
			if (typeof input.edit.settings !== "function") throw new Error("no pick");
			const picked = input.edit.settings(base);
			input.beforeTransition?.();
			return answer === "waits"
				? { kind: "waits", atRest: kept({ effort: { id: picked.effort ?? null } }), reasonCode: "agent_working" }
				: {
						kind: "applied",
						result: {
							selectionRevision: 8,
							providerConversationRef: "conversation-1",
							launchSelection: picked,
						},
					};
		},
	);
}

const request = (
	patch: Partial<Parameters<typeof requestAgentLaunchSelectionChange>[0]> = {},
) =>
	requestAgentLaunchSelectionChange({
		agentId: "agent-1",
		update: (source) => ({ ...source, effort: "xhigh" }),
		...patch,
	});

beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({
		agents: [managedAgentFixture({ conversationId: "conversation-1" })],
		sessionAgentRuntimeState: {},
	});
});

describe("a model or effort for a running agent", () => {
	it("is applied at once to an agent at rest", async () => {
		backend("applies");
		expect(await request()).toMatchObject({
			outcome: "applied",
			value: {
				conversationId: "conversation-1",
				settings: { ...selection, effort: "xhigh" },
			},
		});
		expect(mocks.atRest).toHaveBeenCalledOnce();
		expect(mocks.atRest.mock.calls[0][0]).toMatchObject({ agentId: "agent-1" });
	});

	it("waits at a working agent's backend, over what already waits there", async () => {
		// The backend's reading had a model waiting: the pick is built on it.
		backend("waits", { ...selection, model: "gpt-6-nova" });
		expect(await request()).toEqual({
			outcome: "pending",
			value: {
				conversationId: "conversation-1",
				settings: { ...selection, model: "gpt-6-nova", effort: "xhigh" },
				requestId: "change-1",
				reasonCode: "agent_working",
			},
		});
	});

	it("keeps the permission mode the agent runs on when the pick names none", async () => {
		backend("waits", { ...selection, permissionMode: "skip_permissions" });
		expect(
			await request({
				update: ({ model }) => ({ model, effort: "xhigh" }) as never,
			}),
		).toMatchObject({
			outcome: "pending",
			value: { settings: { effort: "xhigh", permissionMode: "skip_permissions" } },
		});
	});

	it("is not sent once its surface shows another agent or conversation", async () => {
		backend("applies");
		await expect(request({ isCurrent: () => false })).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
	});

	it("names the agent's backend and the route its surface read", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({
					conversationId: "conversation-1",
					runtimeBinding: managedBindingFixture({ backendProfileId: "local" }),
				}),
			],
		});
		const authority = testDureBackendRouteAuthority("local", "gen-local");
		backend("applies");
		await request({
			backendProfileId: "local",
			expectedRouteAuthority: authority,
			expected: { expectedSourceRevision: 7 },
		});
		expect(mocks.atRest.mock.calls[0][0]).toMatchObject({
			agentId: "agent-1",
			backendProfileId: "local",
			expectedRouteAuthority: authority,
			expectedSourceRevision: 7,
		});
	});
});

describe("the model and effort that wait for an agent's rest", () => {
	it("are read in one place: the change, what the agent will run with, and why it ended", () => {
		expect(pendingLaunchSelectionChange(undefined, selection)).toBeUndefined();
		expect(pendingLaunchSelectionChange({}, selection)).toBeUndefined();
		expect(
			pendingLaunchSelectionChange(
				{ atRest: kept({ model: { id: "gpt-6-nova" } }) },
				selection,
			),
		).toEqual({
			requestId: "change-1",
			selection: { ...selection, model: "gpt-6-nova" },
			error: undefined,
		});
		expect(
			pendingLaunchSelectionChange(
				{ atRest: kept({ effort: { id: null } }, "deadline_passed") },
				selection,
			),
		).toEqual({
			requestId: "change-1",
			selection: { ...selection, effort: null },
			error: "deadline_passed",
		});
	});

	// After a restart the record names the change before the agent's
	// selection is read: the parts it leaves alone would read as Auto and
	// Default.
	it("are not shown until what the agent runs with is read", () => {
		expect(
			pendingLaunchSelectionChange(
				{ atRest: kept({ model: { id: "gpt-6-nova" } }) },
				undefined,
			),
		).toBeUndefined();
	});

	it("are not an account or a move into Chat that waits alone", () => {
		expect(
			pendingLaunchSelectionChange(
				{
					atRest: kept({
						account: { id: "account-1" },
						interactionProfile: "structured_protocol",
					}),
				},
				selection,
			),
		).toBeUndefined();
		// The app's own switch, for an agent with no backend switch, is an
		// account alone.
		expect(
			pendingLaunchSelectionChange(
				{
					pendingCredentialSwitch: {
						requestId: "pending-1",
						targetCredentialId: "account-1",
					} as DeferredCredentialSwitchIntentV1,
				},
				selection,
			),
		).toBeUndefined();
	});
});
