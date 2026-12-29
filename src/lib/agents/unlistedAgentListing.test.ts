import { describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { mergeRecoveryWaits } from "@/lib/agents/agentRecoveryWaitRuntime";
import { installAgentRuntimeChangeWatch } from "@/lib/agents/agentRuntimeChangeWatch";
import { installAgentRuntimeProjectionReconciliationRuntime } from "@/lib/agents/agentRuntimeProjectionReconciliationRuntime";
import {
	projectAgentRuntimeAtRest,
	projectAgentRuntimeTransition,
} from "@/lib/agents/agentRuntimeStoreProjector";
import type { DureAgentRuntimeChangeEventV1 } from "@/lib/ipc/dureAgentRuntimeChanges";
import { createDureAgentRuntimeClient, type DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { agentKey } from "@/lib/work/conversationList";
import { workRowBox } from "@/lib/work/workRowBox";
import { readWorkConversationList } from "@/lib/work/workRows";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";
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
	presentEndedTerminal: vi.fn().mockResolvedValue(undefined),
	presentChat: vi.fn().mockResolvedValue(undefined),
	presentEndedChat: vi.fn().mockResolvedValue(undefined),
	...patch,
});
const chatDeps = (patch: Record<string, unknown> = {}) =>
	deps({
		inspect: vi.fn().mockResolvedValue(chat),
		readRunLaunch: vi.fn().mockResolvedValue(chatLaunch),
		...patch,
	});

describe("listUnlistedAgent", () => {
	it("follows a wake to a new session and account in the same Work row without a registered project", async () => {
		const before = useStore.getState();
		const attention = useAgentAttention.getState();
		const agentId = receipt.agentId;
		const key = agentKey("local", agentId);
		const rows = () => readWorkConversationList([]).rows.filter((row) => row.key === key);
		const child = { profile: "local", current: () => true, absent: vi.fn() };
		const asleep = {
			state: "dormant", restingSinceMs: 5, targetInteractionProfile: "native_cli",
			targetExecutionProfile: executionProfile, routeAuthority, projectionContext: context,
		};
		const inspect = vi.fn().mockResolvedValue(asleep);
		const warn = vi.fn();
		const reconciler = installAgentRuntimeProjectionReconciliationRuntime({
			subscribeCensus: () => () => {},
			snapshot: useStore.getState,
			inspect,
			project: projectAgentRuntimeTransition,
			projectAtRest: projectAgentRuntimeAtRest,
			convergeUnmanaged: vi.fn(),
			warn,
		});
		let announce: ((event: DureAgentRuntimeChangeEventV1) => void) | undefined;
		useStore.setState({ agents: [managedAgentFixture({ id: "agent-lead" })], projects: [] });
		const stopAttention = installAgentAttentionWatch();
		const stop = installAgentRuntimeChangeWatch(reconciler.request, async (profile, emit) => {
			if (profile === "local") announce = emit;
			return { close: async () => {} };
		}, vi.fn());
		try {
			expect(await listUnlistedAgent(agentId, { child }, {
				inspect,
				readAgentRun: vi.fn().mockResolvedValue(run),
				readRunLaunch: vi.fn().mockResolvedValue({ ...terminalLaunch, permissionMode: "default" }),
			})).toBe(true);
			const listed = () => useStore.getState().agents.filter((agent) => agent.id === agentId);
			expect(listed()).toMatchObject([{ projectId: agentId, sessionId: "session-area", accountId: "account-b" }]);
			expect(useStore.getState().agentActivity[agentId]).toBe("exited");
			useAgentAttention.setState({ restingSince: { [agentId]: 5 } });
			expect(rows()).toMatchObject([{ agent: { lead: agentKey("local", "agent-lead") } }]);
			inspect.mockResolvedValue({
				...terminal, backendProfileId: "local", selectionRevision: 3,
				stopFence: { ...generation, terminalEpoch: "woken" },
				executionProfile: { ...executionProfile, reference_id: "account-c" },
				launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
			});
			announce!({ kind: "changed", agentIds: [agentId] });
			await vi.waitFor(() => expect(listed()).toMatchObject([{
				projectId: agentId, sessionId: "session-switched", accountId: "account-c",
				runtimeBinding: { sessionId: "session-switched", credentialId: "account-c" },
				skipPermissions: true, runParent: { agentId: "agent-lead" },
			}]));
			expect(warn).not.toHaveBeenCalled();
			expect(useStore.getState().agentActivity[agentId]).toBe("connecting");
			expect(useStore.getState().projects).toEqual([]);
			useAgentAttention.setState({ restingSince: {} });
			useStore.setState({
				sessionAgentRuntimeState: {
					"session-switched": {
						lifecycle: "running", activity: "working", attention: "none", terminalEpoch: "woken",
						revision: "1", observedThroughOutputSeq: "1", source: "provider_event", turnCompletedCount: "0",
					},
				},
				sessionAgentRuntimeObservers: { "session-switched": { watch: "woken" } },
			});
			expect(useAgentAttention.getState().displayStates[agentId]).toBe("working");
			expect(rows()).toMatchObject([{ agent: {
				session: "live", lead: agentKey("local", "agent-lead"),
				app: { sessionId: "session-switched", accountId: "account-c" },
			} }]);
		} finally {
			stop();
			stopAttention();
			reconciler.stop();
			useStore.setState(before, true);
			useAgentAttention.setState(attention, true);
		}
	});

	it.each(["native_cli", "structured_protocol"])("does not restore old launch permissions on a resting %s child", async (targetInteractionProfile) => {
		const launch = targetInteractionProfile === "native_cli" ? terminalLaunch :
			{ ...chatLaunch, interactionSessionId: "interaction-area" };
		const child = { profile: "local", current: () => true, absent: vi.fn() };
		const using = deps({
			inspect: vi.fn().mockResolvedValue({
				state: "dormant", restingSinceMs: 5, targetInteractionProfile,
				targetExecutionProfile: executionProfile, routeAuthority, projectionContext: context,
			}),
			readRunLaunch: vi.fn().mockResolvedValue({ ...launch, permissionMode: "skip_permissions" }),
		});
		expect(await listUnlistedAgent(receipt.agentId, { child }, using)).toBe(true);
		const present = targetInteractionProfile === "native_cli" ? using.presentEndedTerminal : using.presentEndedChat;
		expect(present.mock.calls[0][0].permissionMode).toBe("default");
	});

	it.each([
		{ targetInteractionProfile: "native_cli", projects: [project] },
		{ targetInteractionProfile: "native_cli", projects: [] },
		{ targetInteractionProfile: "structured_protocol", projects: [] },
	])(
		"opens a resting $targetInteractionProfile child under its lead on its own work (projects: $projects.length)",
		async ({ targetInteractionProfile, projects }) => {
			const agentId = receipt.agentId;
			const invokeCommand = vi.fn().mockResolvedValue({
				...agentRuntimeBackendEnvelope({ agentId }),
				result: {
					schemaVersion: 1, agentId, state: "transitioning", stage: "source_stopped",
					operationId: "rest-again", journalRevision: 2, deferredTarget: { state: "waiting" },
					targetInteractionProfile, targetExecutionProfile: executionProfile, projectionContext: context,
					restingSinceMs: 5, providerConversationRef: "conversation-now",
				},
			});
			const client = createDureAgentRuntimeClient({ invokeCommand });
			const launch = targetInteractionProfile === "native_cli" ? terminalLaunch :
				{ ...chatLaunch, interactionSessionId: "interaction-area" };
			const child = { profile: "local", current: () => true, absent: vi.fn() };
			const before = useStore.getState();
			const attention = useAgentAttention.getState();
			try {
				useStore.setState({ agents: [managedAgentFixture({ id: "agent-lead" })], projects });
				expect(await listUnlistedAgent(agentId, { child }, {
					inspect: () => client.inspect(agentId),
					readAgentRun: vi.fn().mockResolvedValue(run),
					readRunLaunch: vi.fn().mockResolvedValue({ ...launch, providerId: "codex", permissionMode: "default" }),
				})).toBe(true);
				expect(child.absent).not.toHaveBeenCalled();
				expect(useStore.getState().agentActivity[agentId]).toBe("exited");
				useAgentAttention.setState({ displayStates: { [agentId]: "exited" } });
				const lists = { waits: [], signedOutSwitches: [], resting: { since: { [agentId]: 5 }, afterFailure: {} } };
				const covers = new Map(useStore.getState().agents.map((a) => [a.id, agentCredentialReferenceId(a)]));
				const reports = new Map([["local", { lists, covers, failures: 0 }]]);
				useAgentAttention.getState().setRecoveryFacts(mergeRecoveryWaits(useStore.getState(), reports));
				expect(useAgentAttention.getState().restingSince[agentId]).toBe(5);
				const row = readWorkConversationList([]).rows.find((item) => item.key === agentKey("local", agentId));
				expect(row?.direct).toBeUndefined();
				expect(row?.agent).toMatchObject({
					lead: agentKey("local", "agent-lead"),
					app: { provider: "claude", executionProfile, conversationId: "conversation-now" },
				});
				expect(workRowBox({ written: false, app: row?.agent?.app }, undefined)).toBe("agentWork");
			} finally {
				useStore.setState(before, true);
				useAgentAttention.setState(attention, true);
			}
		},
	);

	it("does not list a dormant child without the backend's rest observation", async () => {
		const child = { profile: "local", current: () => true, absent: vi.fn() };
		const using = deps({ inspect: vi.fn().mockResolvedValue({ ...terminal, state: "dormant" }) });
		expect(await listUnlistedAgent("agent-area", { child }, using)).toBe(false);
		expect(using.readAgentRun).not.toHaveBeenCalled();
	});

	it("does not list a resting Run with no parent even if a later manager choice names it", async () => {
		const child = { profile: "local", current: () => true, absent: vi.fn() };
		const using = deps({
			inspect: vi.fn().mockResolvedValue({
				state: "dormant", restingSinceMs: 5, targetInteractionProfile: "native_cli",
				targetExecutionProfile: executionProfile, routeAuthority, projectionContext: context,
			}),
			readRunLaunch: vi.fn().mockResolvedValue({ ...terminalLaunch, parent: undefined, permissionMode: "default" }),
		});
		expect(await listUnlistedAgent("agent-area", { child }, using)).toBe(false);
		expect(using.presentEndedTerminal).not.toHaveBeenCalled();
	});

	it("does not present an exited child from a manager hint as an ended Work agent", async () => {
		const child = { profile: "local", current: () => true, absent: vi.fn() };
		const using = deps();
		using.presentTerminal.mockRejectedValue({ code: "managed_session_exited" });
		expect(await listUnlistedAgent("agent-area", { child }, using)).toBe(false);
		expect(child.absent).toHaveBeenCalledWith("ended");
		expect(using.presentEndedTerminal).not.toHaveBeenCalled();
	});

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
		const invalid = chatDeps({ readProjects: () => [], ensureProject, readRunLaunch: vi.fn().mockResolvedValue(terminalLaunch) });
		expect(await listUnlistedAgent("agent-area", { work }, invalid as never)).toBe(false);
		expect(ensureProject).toHaveBeenCalledOnce();
	});

	it.each([
		["running Chat", () => chatDeps({ readProjects: () => [], ensureProject: vi.fn() }), "presentChat"],
		["running terminal", () => deps({ readProjects: () => [], ensureProject: vi.fn() }), "presentTerminal"],
	] as const)("lists a %s in a project this app hasn't added with its place alone (#3622)", async (_label, make, present) => {
		const using = make();
		for (const work of [
			{ profile: "local", current: () => true },
			{ profile: "local", current: () => true, startedHere: () => false },
		]) {
			expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(true);
			expect(vi.mocked(using[present]).mock.lastCall?.[1]).toEqual({
				id: "agent-area", name: "", path: "/repo", isRepo: false, kind: "local",
			});
		}
		expect((using as unknown as { ensureProject: ReturnType<typeof vi.fn> }).ensureProject).not.toHaveBeenCalled();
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

	it("lists a stopped Work terminal Run without resurrecting removed or admitted-close agents", async () => {
		const stoppedTerminal = {
			state: "closed",
			agentId: "agent-area",
			operationId: "runtime-close-1",
			stage: "stopped",
			closedBy: "runtime_stop",
			providerConversationRef: "conversation-stopped-1",
			source: {
				selectionRevision: 4,
				interactionProfile: "native_cli",
				launchSelection: { model: null, effort: null, permissionMode: "auto_edit" },
				executionProfile,
			},
			backend: { id: "dure-local", generation: "local-v1" },
			backendProfileId: "local",
			routeAuthority,
			projectionContext: context,
		} as unknown as DureAgentRuntimeProjectionInspectResultV1;
		const work = { profile: "local", current: () => true };

		// Stopped Work terminal Run is listed via presentEndedTerminal.
		const using = deps({ inspect: vi.fn().mockResolvedValue(stoppedTerminal) });
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(true);
		expect(using.presentTerminal).not.toHaveBeenCalled();
		expect(using.presentEndedTerminal).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-area",
				agentName: "lead-agents",
				operationId: "spawn-area",
				executionProfile,
				permissionMode: "auto_edit",
				providerConversationRef: "conversation-stopped-1",
				preparedSessionId: "session-area",
				sessionId: "session-area",
				launchIdempotencyKey: "spawn-runtime:spawn-area",
				generation,
				projectPath: "/repo",
				worktree: receiptWorktree,
				parent: { agentId: "agent-lead" },
				startedAtMs: 1_797_000_000_000,
			}),
			project,
		);

		// Removed agents (closedBy: "agent_removal"), in-progress closes
		// (stage: "admitted"), and non-Work callers never list a closed runtime.
		for (const [scope, inspectResult] of [
			[{ work }, { ...stoppedTerminal, closedBy: "agent_removal" }],
			[{ work }, { ...stoppedTerminal, stage: "admitted" }],
			[{}, stoppedTerminal],
		] as const) {
			const refused = deps({ inspect: vi.fn().mockResolvedValue(inspectResult) });
			expect(await listUnlistedAgent("agent-area", scope, refused as never)).toBe(false);
			expect(refused.presentEndedTerminal).not.toHaveBeenCalled();
			expect(refused.presentTerminal).not.toHaveBeenCalled();
		}
	});

	it("lists a stopped Work Chat Run via presentEndedChat when its launch supplies interactionSessionId", async () => {
		const stoppedChat = {
			state: "closed",
			agentId: "agent-area",
			operationId: "runtime-close-2",
			stage: "stopped",
			closedBy: "runtime_stop",
			providerConversationRef: "conversation-chat-stopped",
			source: {
				selectionRevision: 2,
				interactionProfile: "structured_protocol",
				launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
				executionProfile,
			},
			backend: { id: "dure-local", generation: "local-v1" },
			backendProfileId: "local",
			routeAuthority,
			projectionContext: context,
		} as unknown as DureAgentRuntimeProjectionInspectResultV1;
		const work = { profile: "local", current: () => true };
		const using = chatDeps({
			inspect: vi.fn().mockResolvedValue(stoppedChat),
			readRunLaunch: vi.fn().mockResolvedValue({
				...chatLaunch,
				interactionSessionId: "interaction-area",
			}),
		});
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(true);
		expect(using.presentChat).not.toHaveBeenCalled();
		expect(using.presentEndedChat).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-area",
				agentName: "lead-agents",
				providerId: "claude",
				executionProfile,
				providerConversationRef: "conversation-chat-stopped",
				interactionSessionId: "interaction-area",
				permissionMode: "skip_permissions",
			}),
			project,
			{ agentId: "agent-lead" },
			receipt.startedAtMs,
			routeAuthority.target,
		);

		// Without interactionSessionId in the launch receipt, list nothing and do not add a project.
		const ensureProject = vi.fn().mockResolvedValue(project);
		const missingSession = chatDeps({
			inspect: vi.fn().mockResolvedValue(stoppedChat),
			readProjects: () => [],
			ensureProject,
		});
		expect(
			await listUnlistedAgent(
				"agent-area",
				{ work: { ...work, startedHere: () => true } },
				missingSession as never,
			),
		).toBe(false);
		expect(ensureProject).not.toHaveBeenCalled();
		expect(missingSession.presentEndedChat).not.toHaveBeenCalled();
	});

	it.each([
		["local session absent", Object.assign(new Error("not found"), { code: "managed_session_not_found" })],
		["local session exited", Object.assign(new Error("exited"), { code: "managed_session_exited" })],
		["remote session absent", new Error("remote_hmux_session_not_found")],
		["remote session exited", new Error("remote_hmux_session_exited")],
	])("falls back to ended presentation in Work when a live terminal Run's Hmux session is gone (%s)", async (_label, error) => {
		const work = { profile: "local", current: () => true };
		const using = deps({ presentTerminal: vi.fn().mockRejectedValue(error) });
		expect(await listUnlistedAgent("agent-area", { work }, using as never)).toBe(true);
		expect(using.presentTerminal).toHaveBeenCalledOnce();
		expect(using.presentEndedTerminal).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-area",
				sessionId: "session-switched",
				providerConversationRef: "conversation-1",
			}),
			project,
		);
	});

	it.each([
		["generation mismatch", Object.assign(new Error("mismatch"), { code: "managed_session_generation_mismatch" })],
		["lookup failed", new Error("hmux_exact_inspection_lookup_failed:EIO")],
		["unprobed", new Error("hmux_exact_inspection_unprobed")],
	])("does not treat non-exit Hmux errors as exited in Work (%s)", async (_label, error) => {
		const work = { profile: "local", current: () => true };
		const using = deps({ presentTerminal: vi.fn().mockRejectedValue(error) });
		await expect(listUnlistedAgent("agent-area", { work }, using as never)).rejects.toBe(error);
		expect(using.presentEndedTerminal).not.toHaveBeenCalled();
	});

	it("keeps non-Work callers strict when a terminal session is absent", async () => {
		const error = Object.assign(new Error("not found"), { code: "managed_session_not_found" });
		const using = deps({ presentTerminal: vi.fn().mockRejectedValue(error) });
		await expect(listUnlistedAgent("agent-area", {}, using as never)).rejects.toBe(error);
		expect(using.presentEndedTerminal).not.toHaveBeenCalled();
	});

	it("lists a headless Windows Chat Run in Work across slash, case, and default worktree spellings (#5195)", async () => {
		const winProject = { id: "app-win", name: "repo", path: "C:\\Users\\Dev\\Repo", kind: "local", isRepo: true } as Project;
		const work = { profile: "local", current: () => true };

		// Dedicated worktree without explicit rootPath (falls back to defaultWorktreePath).
		const dedicatedCtx = {
			...context,
			project: { projectId: "project-1", rootPath: "C:\\Users\\Dev\\Repo\\" },
			workspace: { ...context.workspace, rootPath: "c:/users/dev/repo/.worktrees/area" },
		};
		const usingDedicated = chatDeps({
			inspect: vi.fn().mockResolvedValue({ ...chat, projectionContext: dedicatedCtx }),
			readRunLaunch: vi.fn().mockResolvedValue({
				...chatLaunch,
				worktree: { kind: "dedicated", branch: "agent/area", directoryName: "area" },
			}),
			readProjects: () => [winProject],
		});
		expect(await listUnlistedAgent("agent-area", { work }, usingDedicated as never)).toBe(true);
		expect(usingDedicated.presentChat).toHaveBeenCalledWith(
			expect.objectContaining({ interactionSessionId: "interaction-area" }),
			winProject,
			{ agentId: "agent-lead" },
			1_797_000_000_000,
			routeAuthority.target,
		);

		// Project root with extended-length prefix vs normal Windows path.
		const rootCtx = {
			...context,
			project: { projectId: "project-1", rootPath: "\\\\?\\C:\\Users\\Dev\\Repo\\" },
			workspace: { ...context.workspace, rootPath: "C:/Users/Dev/Repo" },
		};
		const usingRoot = chatDeps({
			inspect: vi.fn().mockResolvedValue({ ...chat, projectionContext: rootCtx }),
			readRunLaunch: vi.fn().mockResolvedValue({
				...chatLaunch,
				worktree: { kind: "project_root" },
			}),
			readProjects: () => [winProject],
		});
		expect(await listUnlistedAgent("agent-area", { work }, usingRoot as never)).toBe(true);
		expect(usingRoot.presentChat).toHaveBeenCalledWith(
			expect.objectContaining({ worktree: { kind: "project_root" } }),
			winProject,
			{ agentId: "agent-lead" },
			1_797_000_000_000,
			routeAuthority.target,
		);
	});
});
