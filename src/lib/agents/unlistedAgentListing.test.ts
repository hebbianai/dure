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
const routeAuthority = { profileId: "local", target: { source: "local", hostId: "local" }, backend: { id: "dure-local", generation: "local-v1" } };
// A terminal Agent its account switch moved to another Session.
const terminal = {
	state: "stable",
	agentId: "agent-area",
	providerId: "claude",
	interactionProfile: "native_cli",
	executionProfile,
	providerConversationRef: "conversation-1",
	launchSelection: { model: null, effort: null, permissionMode: "auto_edit" },
	sessionId: "session-switched",
	workspaceId: "workspace-1",
	launchIdempotencyKey: "switch-launch",
	stopFence: generation,
	routeAuthority,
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
	routeAuthority,
	projectionContext: context,
} as unknown as DureAgentRuntimeProjectionInspectResultV1;
const run = { operationId: "spawn-area" };
const receiptWorktree = {
	kind: "dedicated",
	branch: "agent/area",
	directoryName: "area",
	rootPath: "/repo/.worktrees/area",
};
const receipt = {
	operationId: "spawn-area",
	workspaceId: "workspace-1",
	providerId: "claude",
	agentId: "agent-area",
	agentName: "lead-agents",
	projectId: "project-1",
	parent: { agentId: "agent-lead" },
	startedAtMs: 1_797_000_000_000,
	worktree: receiptWorktree,
};
const terminalLaunch = {
	interactionProfile: "native_cli",
	...receipt,
	preparedSessionId: "session-area",
	sessionId: "session-area",
	launchIdempotencyKey: "spawn-runtime:spawn-area",
	generation,
};
const chatLaunch = { interactionProfile: "structured_protocol", ...receipt };
const project = { id: "app-project", name: "repo", path: "/repo", kind: "local", isRepo: true } as Project;

const deps = (patch: Record<string, unknown> = {}) => ({
	inspect: vi.fn().mockResolvedValue(terminal),
	readAgentRun: vi.fn().mockResolvedValue(run),
	readRunLaunch: vi.fn().mockResolvedValue(terminalLaunch),
	readProjects: () => [project],
	presentTerminal: vi.fn().mockResolvedValue(undefined),
	presentChat: vi.fn().mockResolvedValue(undefined),
	...patch,
});
const chatDeps = (patch: Record<string, unknown> = {}) =>
	deps({
		inspect: vi.fn().mockResolvedValue(chat),
		readRunLaunch: vi.fn().mockResolvedValue(chatLaunch),
		...patch,
	});

describe("listUnlistedAgent", () => {
	it("reads a Work conversation's own backend even when the same path is also local", async () => {
		const target = { source: "ssh", hostId: "remote", remote: { host: "example.test", port: 22, user: "dev" } };
		const authority = { ...routeAuthority, profileId: "remote", target };
		const server = { ...project, id: "server-project", kind: "ssh", sshHostId: "machine" };
		const using = chatDeps({
			inspect: vi.fn().mockResolvedValue({ ...chat, backendProfileId: "remote", routeAuthority: authority }),
			readProjects: () => [project, server],
			readHosts: () => [{ id: "machine", ...target.remote }],
		});
		const work = { profile: "remote", current: () => true };
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(true);
		expect(using.inspect).toHaveBeenCalledWith({ agentId: "agent-area", backendProfileId: "remote" });
		expect(using.readAgentRun).toHaveBeenCalledWith("agent-area", authority);
		expect(using.presentChat).toHaveBeenCalledWith(
			expect.objectContaining({ backendProfileId: "remote", interactionSessionId: "interaction-area" }),
			server, { agentId: "agent-lead" }, receipt.startedAtMs, target,
		);
	});

	it("uses an agent-owned folder in Work without registering it as a project", async () => {
		const owned = {
			...context,
			project: { projectId: "agent-area", rootPath: "/owned" },
			workspace: { ...context.workspace, projectId: "agent-area", rootPath: "/owned" },
		};
		const using = chatDeps({
			inspect: vi.fn().mockResolvedValue({ ...chat, projectionContext: owned }),
			readRunLaunch: vi.fn().mockResolvedValue({ ...chatLaunch, projectId: "agent-area", worktree: { kind: "project_root" } }),
			readProjects: () => [],
		});
		const work = { profile: "local", current: () => true };
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(true);
		expect(using.presentChat.mock.calls[0][1]).toMatchObject({ id: "agent-area", path: "/owned", isRepo: false });
	});

	it("registers only the folder New just chose and only after checking the Run", async () => {
		const ensureProject = vi.fn().mockResolvedValue(project);
		const using = chatDeps({ readProjects: () => [], ensureProject });
		const work = { profile: "local", current: () => true, startedHere: (path: string) => path === "/repo" };
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(true);
		expect(ensureProject).toHaveBeenCalledExactlyOnceWith("/repo", undefined);
		expect(using.presentChat.mock.calls[0][1]).toBe(project);
		const old = { ...work, startedHere: () => false };
		expect(await listUnlistedAgent("agent-area", { work: old }, using as never)).toBe(false);
		const invalid = chatDeps({ readProjects: () => [], ensureProject, readRunLaunch: vi.fn().mockResolvedValue(terminalLaunch) });
		expect(await listUnlistedAgent("agent-area", { work }, invalid as never)).toBe(false);
		expect(ensureProject).toHaveBeenCalledOnce();
	});

	it("does not adopt a response from a namesake on another backend", async () => {
		const using = chatDeps();
		const work = { profile: "server", current: () => true };
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(false);
		expect(using.readAgentRun).not.toHaveBeenCalled();
		expect(using.presentChat).not.toHaveBeenCalled();
	});

	it("does not publish a late Work read or fall back to a terminal with no Run", async () => {
		const work = { profile: "local", current: () => false };
		const using = chatDeps();
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(false);
		expect(using.presentChat).not.toHaveBeenCalled();
		const missing = deps({ readAgentRun: vi.fn().mockResolvedValue(undefined) });
		expect(await listUnlistedAgent("agent-area", { work: { ...work, current: () => true } }, missing as never)).toBe(false);
		expect(missing.presentTerminal).not.toHaveBeenCalled();
	});

	it("lists a terminal Agent as its Run presents it, on the Session it runs in now", async () => {
		const using = deps();
		expect(await listUnlistedAgent("agent-area", {}, using as never)).toBe(true);
		expect(using.inspect).toHaveBeenCalledWith({ agentId: "agent-area", backendProfileId: "local" });
		// The receipt is read on the backend generation that answered.
		expect(using.readRunLaunch).toHaveBeenCalledWith(routeAuthority, "agent-area", "spawn-area");
		expect(using.presentTerminal).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-area",
				agentName: "lead-agents",
				operationId: "spawn-area",
				executionProfile,
				permissionMode: "auto_edit",
				providerConversationRef: "conversation-1",
				preparedSessionId: "session-area",
				sessionId: "session-switched",
				launchIdempotencyKey: "switch-launch",
				generation,
				projectPath: "/repo",
				worktree: receiptWorktree,
				parent: { agentId: "agent-lead" },
				startedAtMs: 1_797_000_000_000,
			}),
			project,
		);
		expect(using.presentChat).not.toHaveBeenCalled();
	});

	it("lists a Chat Agent as its Run presents it, with the account and permissions it runs with now", async () => {
		const using = chatDeps();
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
				// `dure run` presents a Chat without one, and so must this.
				providerConversationRef: null,
				worktree: receiptWorktree,
				permissionMode: "skip_permissions",
				interactionProfile: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-area",
			},
			project,
			{ agentId: "agent-lead" },
			// When its Run started: the Agent keeps it.
			1_797_000_000_000,
			routeAuthority.target,
		);
		expect(using.presentTerminal).not.toHaveBeenCalled();
	});

	it("lists an Agent moved to its project's own folder at the project root", async () => {
		const atRoot = {
			...chat,
			projectionContext: { ...context, workspace: { ...context.workspace, rootPath: "/repo/" } },
		};
		const using = chatDeps({ inspect: vi.fn().mockResolvedValue(atRoot) });
		await listUnlistedAgent("agent-area", {}, using as never);
		expect(using.presentChat).toHaveBeenCalledWith(
			expect.objectContaining({ worktree: { kind: "project_root" } }),
			project,
			{ agentId: "agent-lead" },
			// When its Run started: the Agent keeps it.
			1_797_000_000_000,
			routeAuthority.target,
		);
	});

	it("lists a terminal Agent without a Run by its runtime, under its ID", async () => {
		const using = deps({ readAgentRun: vi.fn().mockResolvedValue(undefined) });
		expect(await listUnlistedAgent("agent-area", {}, using as never)).toBe(true);
		expect(using.readRunLaunch).not.toHaveBeenCalled();
		expect(using.presentTerminal).toHaveBeenCalledWith(
			expect.objectContaining({
				identity: "agent_runtime",
				agentName: "agent-area",
				sessionId: "session-switched",
				// The backend records no branch for it.
				worktree: { kind: "existing_checkout", branch: "", rootPath: "/repo/.worktrees/area" },
			}),
			project,
		);
	});

	it("lists a Chat a person put in Plan mode (#2905)", async () => {
		const planning = { ...chat, launchSelection: { model: null, effort: null, permissionMode: "plan" } };
		const using = chatDeps({ inspect: vi.fn().mockResolvedValue(planning) });
		expect(await listUnlistedAgent("agent-area", {}, using as never)).toBe(true);
		expect(using.presentChat).toHaveBeenCalledWith(
			expect.objectContaining({ permissionMode: "plan" }),
			project,
			{ agentId: "agent-lead" },
			// When its Run started: the Agent keeps it.
			1_797_000_000_000,
			routeAuthority.target,
		);
	});

	it.each<[string, Record<string, unknown>]>([
		["the backend doesn't run it", { inspect: vi.fn().mockResolvedValue({ state: "unmanaged", agentId: "agent-area" }) }],
		["its runtime is changing", { inspect: vi.fn().mockResolvedValue({ ...chat, state: "transitioning" }) }],
		["the app has no project for it, which only a person adds", { readProjects: () => [{ ...project, path: "/elsewhere" }] }],
		["a Chat has no Run to present", { readAgentRun: vi.fn().mockResolvedValue(undefined) }],
		["its Run started it as a terminal", { readRunLaunch: vi.fn().mockResolvedValue(terminalLaunch) }],
		[
			"it works in a folder its Run didn't start it in",
			{ readRunLaunch: vi.fn().mockResolvedValue({ ...chatLaunch, worktree: { ...receiptWorktree, rootPath: "/repo/.worktrees/other" } }) },
		],
	])("lists nothing when %s", async (_why, patch) => {
		const using = chatDeps(patch);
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
