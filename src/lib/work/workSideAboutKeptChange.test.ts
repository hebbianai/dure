// A Model pick in About for a working agent, through the real launch selection
// change: only the agent's backend is stood in, which keeps the pick for the
// agent's rest (#3902).
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import { pendingLaunchSelectionChange } from "@/lib/agents/agentRuntimeLaunchSelectionChange";
import type { AgentRuntimeAtRestRequest } from "@/lib/agents/agentRuntimeTransitionAction";
import {
	resolveAboutLaunchFacts,
	updateAgentLaunchSelection,
} from "@/lib/work/workSideAbout";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import type { Project } from "@/types";

const mocks = vi.hoisted(() => ({ atRest: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/agents/agentRuntimeTransitionAction")
	>()),
	transitionAgentRuntimeAtRest: mocks.atRest,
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
const kept = () =>
	pendingLaunchSelectionChange(useStore.getState().agents[0], running);

beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({ projects: [project], agents: [working], accounts: [] });
	// The backend keeps a working agent's change, and the agent's record
	// takes what it keeps.
	mocks.atRest.mockImplementation(async (request: AgentRuntimeAtRestRequest) => {
		const { settings } = request.edit;
		if (typeof settings !== "function") throw new Error("no settings asked");
		const asked = settings(running);
		const atRest: AgentRuntimeAtRestV1 = {
			changeId: "change-1",
			askedRevision: 7,
			choice: {
				...(asked.model !== running.model && { model: { id: asked.model } }),
				...(asked.effort !== running.effort && {
					effort: { id: asked.effort },
				}),
			},
			askedAtMs: 1,
			deadlineMs: 2,
		};
		useStore.setState((state) => ({
			agents: state.agents.map((agent) => ({ ...agent, atRest })),
		}));
		return { kind: "waits", atRest };
	});
});

describe("About's Model and Effort for a working agent", () => {
	it("keeps the pick for when the agent rests instead of refusing it, and shows it on its row alone", async () => {
		expect(
			await updateAgentLaunchSelection("agent-a", "model", "claude-sonnet-4-6", {
				backendProfileId: "local",
			}),
		).toEqual({});
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ agentId: "agent-a", backendProfileId: "local" }),
			expect.anything(),
		);
		expect(kept()).toMatchObject({
			requestId: "change-1",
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
	});
});
