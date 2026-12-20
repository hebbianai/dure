import { describe, expect, it, vi } from "vitest";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import type { Project } from "@/types";
import { listUnlistedAgent } from "./unlistedAgentListing";

const executionProfile = {
	kind: "credential_reference",
	reference_id: "account-b",
	credential_generation: "1",
};
const context = {
	schemaVersion: 1,
	identity: { kind: "registered" },
	agent: { agentId: "agent-area", workspaceId: "workspace-1", providerId: "claude" },
	workspace: { workspaceId: "workspace-1", projectId: "project-1", rootPath: "/repo/.worktrees/area" },
	project: { projectId: "project-1", rootPath: "/repo" },
};
const generation = {
	runnerPrincipal: "runner",
	runnerInstance: "instance",
	channelEpoch: "1",
	hostInstanceId: "host",
	terminalEpoch: "terminal",
};
const terminal = {
	state: "stable",
	agentId: "agent-area",
	providerId: "claude",
	interactionProfile: "native_cli",
	executionProfile,
	providerConversationRef: "conversation-1",
	launchSelection: { model: null, effort: null, permissionMode: "auto_edit" },
	sessionId: "session-area",
	workspaceId: "workspace-1",
	launchIdempotencyKey: null,
	stopFence: generation,
	projectionContext: context,
} as unknown as DureAgentRuntimeProjectionInspectResultV1;
// A Chat on another account than the one its Run started it with.
const chat = {
	state: "stable",
	agentId: "agent-area",
	providerId: "claude",
	interactionProfile: "structured_protocol",
	interactionSessionId: "interaction-area",
	executionProfile,
	providerConversationRef: "conversation-1",
	launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
	backend: { id: "dure-local", generation: "local-v1" },
	backendProfileId: "local",
	projectionContext: context,
} as unknown as DureAgentRuntimeProjectionInspectResultV1;
const run = { operationId: "spawn-area", name: "lead-agents", sessionId: "session-area" };
const project = { id: "app-project", name: "repo", path: "/repo", kind: "local", isRepo: true } as Project;

const deps = (patch: Record<string, unknown> = {}) => ({
	inspect: vi.fn().mockResolvedValue(terminal),
	readAgentRun: vi.fn().mockResolvedValue(run),
	readProjects: () => [project],
	presentTerminal: vi.fn().mockResolvedValue(undefined),
	presentChat: vi.fn().mockResolvedValue(undefined),
	...patch,
});
const folder = {
	kind: "existing_checkout",
	branch: "",
	rootPath: "/repo/.worktrees/area",
};

describe("listUnlistedAgent", () => {
	it("lists a terminal Agent by its Run, under the Run's name, with its runtime now", async () => {
		const using = deps();
		expect(await listUnlistedAgent("agent-area", {}, using as never)).toBe(true);
		expect(using.inspect).toHaveBeenCalledWith({ agentId: "agent-area", backendProfileId: "local" });
		expect(using.presentTerminal).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-area",
				agentName: "lead-agents",
				operationId: "spawn-area",
				executionProfile,
				permissionMode: "auto_edit",
				sessionId: "session-area",
				generation,
				projectPath: "/repo",
				// The backend records no branch; nothing else names one.
				worktree: folder,
			}),
			project,
		);
		expect(using.presentChat).not.toHaveBeenCalled();
	});

	it("lists a Chat Agent by its Run, with the account and permissions it runs with now", async () => {
		const using = deps({ inspect: vi.fn().mockResolvedValue(chat) });
		expect(await listUnlistedAgent("agent-area", {}, using as never)).toBe(true);
		expect(using.presentChat).toHaveBeenCalledWith(
			{
				schemaVersion: 1,
				backend: { id: "dure-local", generation: "local-v1" },
				operationId: "spawn-area",
				agentId: "agent-area",
				agentName: "lead-agents",
				projectId: "project-1",
				providerId: "claude",
				executionProfile,
				workspaceId: "workspace-1",
				providerConversationRef: "conversation-1",
				worktree: folder,
				permissionMode: "skip_permissions",
				interactionProfile: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-area",
			},
			project,
			folder,
		);
		expect(using.presentTerminal).not.toHaveBeenCalled();
	});

	it("lists an Agent in the project's own folder at the project root", async () => {
		const atRoot = {
			...chat,
			projectionContext: { ...context, workspace: { ...context.workspace, rootPath: "/repo/" } },
		};
		const using = deps({ inspect: vi.fn().mockResolvedValue(atRoot) });
		await listUnlistedAgent("agent-area", {}, using as never);
		expect(using.presentChat).toHaveBeenCalledWith(
			expect.objectContaining({ worktree: { kind: "project_root" } }),
			project,
			{ kind: "project_root" },
		);
	});

	it.each<[string, Record<string, unknown>]>([
		["the backend doesn't run it", { inspect: vi.fn().mockResolvedValue({ state: "unmanaged", agentId: "agent-area" }) }],
		["its runtime is changing", { inspect: vi.fn().mockResolvedValue({ ...chat, state: "transitioning" }) }],
		["the app has no project for it, which only a person adds", { readProjects: () => [{ ...project, path: "/elsewhere" }] }],
		["a Chat has no Run to present", { inspect: vi.fn().mockResolvedValue(chat), readAgentRun: vi.fn().mockResolvedValue(undefined) }],
		[
			"a Chat plans, which its presentation can't hold",
			{
				inspect: vi.fn().mockResolvedValue({
					...chat,
					launchSelection: { model: null, effort: null, permissionMode: "plan" },
				}),
			},
		],
	])("lists nothing when %s", async (_why, patch) => {
		const using = deps(patch);
		expect(await listUnlistedAgent("agent-area", {}, using as never)).toBe(false);
		expect(using.presentTerminal).not.toHaveBeenCalled();
		expect(using.presentChat).not.toHaveBeenCalled();
	});

	it("lists nothing its caller doesn't accept, and reads no Run for it", async () => {
		const using = deps();
		const accepts = vi.fn().mockReturnValue(false);
		expect(await listUnlistedAgent("agent-area", { accepts }, using as never)).toBe(false);
		expect(accepts).toHaveBeenCalledWith(terminal);
		expect(using.readAgentRun).not.toHaveBeenCalled();
		expect(using.presentTerminal).not.toHaveBeenCalled();
	});
});
