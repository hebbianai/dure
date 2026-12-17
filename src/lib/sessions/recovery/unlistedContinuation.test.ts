import { describe, expect, it, vi } from "vitest";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { managedAgentFixture } from "@/test/agentFixtures";
import { listContinuingAgent } from "./unlistedContinuation";

const ended = managedAgentFixture({
	id: "agent-lead",
	provider: "claude",
	conversationId: "conversation-1",
	worktreePath: "/repo/.worktrees/lead",
});
const writer = { sessionId: "session-moved", workspaceId: "workspace-1" };
const generation = {
	runnerPrincipal: "runner",
	runnerInstance: "instance",
	channelEpoch: "1",
	hostInstanceId: "host",
	terminalEpoch: "terminal",
};
const runtime = {
	state: "stable",
	agentId: "agent-moved",
	providerId: "claude",
	interactionProfile: "native_cli",
	executionProfile: {
		kind: "credential_reference",
		reference_id: "account-b",
		credential_generation: "1",
	},
	providerConversationRef: "conversation-1",
	launchSelection: { model: null, effort: null, permissionMode: "default" },
	sessionId: "session-moved",
	workspaceId: "workspace-1",
	launchIdempotencyKey: null,
	stopFence: generation,
	projectionContext: {
		schemaVersion: 1,
		identity: { kind: "registered" },
		agent: { agentId: "agent-moved", workspaceId: "workspace-1", providerId: "claude" },
		workspace: { workspaceId: "workspace-1", projectId: "project-1", rootPath: "/repo/.worktrees/lead" },
		project: { projectId: "project-1", rootPath: "/repo" },
	},
} as unknown as DureAgentRuntimeProjectionInspectResultV1;
const run = {
	operationId: "spawn-moved",
	name: "claude-1",
	sessionId: "session-moved",
};

const deps = (patch: Partial<Parameters<typeof listContinuingAgent>[3]> = {}) => ({
	readSessionAgentId: vi.fn().mockResolvedValue("agent-moved"),
	readAgentRun: vi.fn().mockResolvedValue(run),
	inspect: vi.fn().mockResolvedValue(runtime),
	present: vi.fn().mockResolvedValue(undefined),
	...patch,
});

describe("listContinuingAgent", () => {
	it("registers a Run an older CLI started, in the ended Agent's folder and on its conversation", async () => {
		const using = deps();
		expect(
			await listContinuingAgent(ended, "conversation-1", writer, using as never),
		).toBe(true);
		expect(using.readSessionAgentId).toHaveBeenCalledWith("session-moved", "workspace-1");
		expect(using.present).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-moved",
				agentName: "claude-1",
				operationId: "spawn-moved",
				launchIdempotencyKey: "spawn-runtime:spawn-moved",
				backendProfileId: "local",
				projectPath: "/repo",
				providerConversationRef: "conversation-1",
				sessionId: "session-moved",
				generation,
				worktree: {
					kind: "existing_workspace",
					sourceAgentId: "agent-lead",
					rootPath: "/repo/.worktrees/lead",
				},
			}),
		);
	});

	it("registers an Agent without a Run by its runtime", async () => {
		const using = deps({ readAgentRun: vi.fn().mockResolvedValue(undefined) });
		await listContinuingAgent(ended, "conversation-1", writer, using as never);
		expect(using.present).toHaveBeenCalledWith(
			expect.objectContaining({ identity: "agent_runtime", agentId: "agent-moved" }),
		);
	});

	it.each<[string, Parameters<typeof deps>[0]]>([
		["nobody knows whose session it is", { readSessionAgentId: vi.fn().mockResolvedValue(undefined) }],
		["it is the ended Agent itself", { readSessionAgentId: vi.fn().mockResolvedValue("agent-lead") }],
		["the backend records another conversation", { inspect: vi.fn().mockResolvedValue({ ...runtime, providerConversationRef: "conversation-9" }) }],
		["the backend records another session", { inspect: vi.fn().mockResolvedValue({ ...runtime, sessionId: "session-9" }) }],
		["its runtime is changing", { inspect: vi.fn().mockResolvedValue({ ...runtime, state: "transitioning" }) }],
	])("lists nothing when %s", async (_why, patch) => {
		const using = deps(patch);
		expect(
			await listContinuingAgent(ended, "conversation-1", writer, using as never),
		).toBe(false);
		expect(using.present).not.toHaveBeenCalled();
	});
});
