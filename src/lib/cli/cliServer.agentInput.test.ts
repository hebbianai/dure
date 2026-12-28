import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as runtime from "@/lib/ipc/dureAgentRuntime";
import { hmux } from "@/lib/ipc";
import * as backend from "@/lib/ipc/dureBackend";
import * as remoteHmux from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { durableAppStorage, useStore } from "@/store";
import { noChoices } from "@/lib/work/workSections";
import { pinnedAgents } from "@/lib/agents/agentPin";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { managedAgentFixture } from "@/test/agentFixtures";
import { startCliServer } from "./cliServer";

const mocks = vi.hoisted(() => ({
	listeners: new Map<
		string,
		(event: { event: string; id: number; payload: unknown }) => unknown
	>(),
	claim: vi.fn(),
	complete: vi.fn(),
	send: vi.fn(),
}));
vi.mock("@/lib/platform/tauriBridge", async (original) => ({
	...(await original<typeof import("@/lib/platform/tauriBridge")>()),
	listenWhenReady: async (
		name: string,
		callback: (event: {
			event: string;
			id: number;
			payload: unknown;
		}) => unknown,
	) => {
		// The app has registered the request listener a moment after it was
		// asked to.
		if (name === "cli:request")
			await new Promise((resolve) => setTimeout(resolve));
		mocks.listeners.set(name, callback);
		return () => {
			mocks.listeners.delete(name);
		};
	},
}));
vi.mock("@tauri-apps/api/webviewWindow", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/webviewWindow")>()),
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("./cliServerObservers", () => ({
	startCliServerObservers: async () => () => {},
}));
vi.mock("./cliRequestBroker", () => ({
	claimCliRequest: mocks.claim,
	completeCliRequest: mocks.complete,
}));
vi.mock("@/lib/agents/chat/agentChatSessionRuntime", () => ({
	sendAgentChatMessage: mocks.send,
}));
vi.mock("@/lib/workspace/window/mountedPaneWindow", async (original) => ({
	...(await original<
		typeof import("@/lib/workspace/window/mountedPaneWindow")
	>()),
	resolveMountedPaneWindow: async (paneId: string) => ({
		schemaVersion: 1,
		paneId,
		desktopId: "chat-space",
		dockviewId: "dock-1",
		windowLabel: "main",
		windowGeneration: "main-generation",
	}),
	revalidateMountedPaneWindow: () => {},
}));
const profile = {
	schemaVersion: 1 as const,
	kind: "structured_protocol" as const,
	backendProfileId: "local",
	interactionSessionId: "interaction-entry",
};
const stops: Array<() => void> = [];
beforeEach(() => {
	mocks.listeners.clear();
	mocks.claim.mockReset().mockResolvedValue(true);
	mocks.complete.mockReset().mockResolvedValue(undefined);
	mocks.send.mockReset().mockResolvedValue({ delivery: "sent" });
	useStore.setState({
		agents: [
			managedAgentFixture({
				id: "entry-chat",
				sessionId: "entry-session",
				runtimeBinding: undefined,
				interactionProfile: profile,
			}),
		],
		spaces: [{ id: "chat-space", name: "Chat" }],
		layouts: { "chat-space": { panels: { "agent:entry-chat": {
			contentComponent: "agent", params: { agentRef: { agentId: "entry-chat" } },
		} } } },
		chatDrafts: {},
		projects: [],
	});
});
afterEach(() => {
	vi.restoreAllMocks();
	for (const stop of stops.splice(0)) stop();
	expect(mocks.listeners.has("cli:request")).toBe(false);
	expect(mocks.listeners.has("dure://pane-owner/request")).toBe(false);
});
it("hears requests before it tells other windows which Spaces and panes it shows", async () => {
	stops.push(await startCliServer());
	const heard = [...mocks.listeners.keys()];
	const requests = heard.indexOf("cli:request");
	expect(requests).toBeGreaterThanOrEqual(0);
	// A window that answers is handed requests at once, also while its page
	// still loads.
	for (const question of [
		"dure://cli/space-owner/request",
		"dure://pane-owner/request",
	]) {
		expect(heard.indexOf(question)).toBeGreaterThan(requests);
	}
});

it("preserves no-enter through the actual cli:request listener and completes a draft receipt without submitting", async () => {
	stops.push(await startCliServer());
	const listener = mocks.listeners.get("cli:request");
	expect(listener).toBeDefined();
	await listener?.({
		event: "cli:request",
		id: 1,
		payload: {
			reqId: "entry-request",
			action: "agent.input",
			params: {
				name: "entry-chat",
				sessionId: "entry-session",
				targetPanelId: "agent:entry-chat",
				expectedInteractionProfile: profile,
				text: "한글 초안",
				enter: false,
			},
		},
	});
	expect(mocks.send).not.toHaveBeenCalled();
	expect(mocks.complete).toHaveBeenCalledWith(
		"entry-request",
		expect.objectContaining({
			ok: true,
			input: expect.objectContaining({
				enter: false,
				receipt: { kind: "structured_chat", delivery: "drafted" },
			}),
		}),
		"agent.input",
	);
	expect(
		Object.values(useStore.getState().chatDrafts["entry-chat"])[0].text,
	).toBe("한글 초안");
});

it("claims Work changes once, updates the row menu's state and leaves the agent and pane alone", async () => {
	stops.push(await startCliServer());
	const before = useStore.getState();
	const listener = mocks.listeners.get("cli:request");
	const move = () => listener?.({
		event: "cli:request",
		id: 1,
		payload: {
			reqId: "move-row",
			action: "work.list",
			params: { schemaVersion: 1, operation: "move", id: "entry-chat", section: "Release" },
		},
	});
	try {
		mocks.claim.mockResolvedValueOnce(false);
		await move();
		expect(mocks.complete).not.toHaveBeenCalled();
		expect(useWorkListChoices.getState().sections).toEqual({});
		await move();
		expect(mocks.complete).toHaveBeenCalledExactlyOnceWith(
			"move-row",
			{
				ok: true,
				work: {
					schemaVersion: 1, operation: "move",
					rows: [expect.objectContaining({ agentId: "entry-chat", profile: "local", section: "Release" })],
				},
			},
			"work.list",
		);
		expect(useWorkListChoices.getState().sections).toEqual({ "local\nentry-chat": "Release" });
		expect(useStore.getState().agents).toBe(before.agents);
		expect(useStore.getState().layouts).toBe(before.layouts);
		expect(mocks.send).not.toHaveBeenCalled();
	} finally {
		useWorkListChoices.setState(noChoices);
	}
});

it("pins and unpins through the same owner as agent panes", async () => {
	stops.push(await startCliServer());
	const listener = mocks.listeners.get("cli:request");
	for (const [id, operation] of ["pin", "unpin"].entries()) {
		await listener?.({
			event: "cli:request", id,
			payload: { reqId: operation, action: "work.list", params: { schemaVersion: 1, operation, id: "entry-chat" } },
		});
		const pinned = operation === "pin";
		expect(mocks.complete.mock.lastCall?.[1]).toMatchObject({ ok: true, work: { rows: [{ pinned }] } });
		expect(pinnedAgents(useStore.getState().pinnedPanes)).toEqual(pinned ? [{ profile: "local", agentId: "entry-chat" }] : []);
	}
});

async function backgroundRun(backendProfileId = "local", parent: object = { parentAgent: { agentId: "lead" } }) {
	const project = { id: "app-project", kind: "local", path: "/repo", name: "repo", isRepo: true } as const;
	useStore.setState({ projects: [project], agents: [] });
	const routeAuthority = { ...testDureBackendRouteAuthority("local", "1"), profileId: backendProfileId };
	const resolveRoute = vi.spyOn(backend, "resolveSelectedDureBackendRouteAuthority").mockResolvedValue(routeAuthority);
	const generation = {
		runnerPrincipal: "runner", runnerInstance: "instance", channelEpoch: "1",
		hostInstanceId: "host", terminalEpoch: "terminal",
	};
	const operationId = "spawn-late";
	const agentId = "agent-late";
	const sessionId = "session-late";
	const workspaceId = "workspace-late";
	const projectId = "backend-project";
	const providerId = "codex";
	const executionProfile = { kind: "provider_default" } as const;
	const worktree = { kind: "project_root" };
	const params = {
		schemaVersion: 1, runtime: "hmux_managed_v1", source: "local", hostId: "local",
		backendProfileId, operationId, agentId, sessionId, workspaceId, generation,
		projectId, projectPath: "/stale", providerId, executionProfile, permissionMode: "default",
		agentName: "stale", worktree,
	};
	const inspect = vi.fn<ReturnType<typeof runtime.createDureAgentRuntimeClient>["inspectExact"]>().mockResolvedValue({
		state: "stable", backend: routeAuthority.backend, routeAuthority, backendProfileId,
		interactionProfile: "native_cli", providerId, agentId, sessionId, workspaceId,
		stopFence: generation, executionProfile, providerConversationRef: null,
		launchSelection: { model: null, effort: null, permissionMode: "default" },
		selectionRevision: 1, launchIdempotencyKey: null,
		projectionContext: {
			schemaVersion: 1, identity: { kind: "registered" }, agent: { agentId, workspaceId, providerId },
			project: { projectId, rootPath: project.path },
			workspace: { workspaceId, projectId, rootPath: project.path },
		},
	});
	vi.spyOn(runtime, "createDureAgentRuntimeClient").mockReturnValue({
		...runtime.createDureAgentRuntimeClient({ profileId: backendProfileId }), inspectExact: inspect,
	});
	const request = vi.fn().mockResolvedValue({
		routeAuthority, backend: routeAuthority.backend,
		result: { schemaVersion: 1, receipt: {
			schemaVersion: 1, operationId, state: "succeeded",
			plan: { operationId, agentId, workspaceId, authority: { projectId, backendId: "local" },
				launch: { interactionProfile: "native_cli", sessionId },
				request: { agentName: "worker", providerId, worktree, ...parent } },
			completed: [
				{ stage: "worktree", attempt: 1, evidence: { stage: "worktree", workspace_id: workspaceId, disposition: "adopted_existing" } },
				{ stage: "runtime_launch", attempt: 1, evidence: { stage: "runtime_launch", session: { sessionId, workspaceId, providerId, ...generation } } },
			],
		} },
	});
	vi.spyOn(backend, "createDureBackendRequester").mockReturnValue(request);
	vi.spyOn(hmux, "inspectSessionsExact").mockResolvedValue([{ outcome: "found", session: {
		sessionId, workspaceId, sessionClass: "managed", lifecycle: "ready", stopFence: generation,
		terminalEpoch: generation.terminalEpoch, outputSeq: "1", capabilities: [],
	} }]);
	const flush = vi.spyOn(durableAppStorage, "flush").mockResolvedValue(undefined);
	mocks.claim.mockResolvedValue(false);
	stops.push(await startCliServer());
	const deliver = (patch = {}) => mocks.listeners.get("cli:request")?.({
		event: "cli:request", id: 1, payload: { reqId: "expired", action: "agent.run-background", params: { ...params, ...patch } },
	});
	return { deliver, resolveRoute, inspect, request, flush, agentId, sessionId, project, operationId, generation, routeAuthority };
}

it.each(["local", "local-primary"])("lists a headless Run on %s when the window takes its registration after the CLI exited", async (profileId) => {
	const { deliver, inspect, request, flush, agentId, sessionId, project, operationId, routeAuthority } = await backgroundRun(profileId);
	const { layouts, stats } = useStore.getState();
	await deliver();
	await deliver();
	expect(useStore.getState().agents).toMatchObject([{
		id: agentId, name: "worker", sessionId, worktreePath: project.path,
		canonicalSpawn: { operationId, backendProfileId: profileId }, runParent: { agentId: "lead" },
	}]);
	expect(useStore.getState().stats.agentsStarted).toBe(stats.agentsStarted + 1);
	expect(useStore.getState().layouts).toBe(layouts);
	expect(inspect).toHaveBeenCalledOnce();
	expect(inspect).toHaveBeenCalledWith(agentId, routeAuthority);
	expect(request).toHaveBeenCalledOnce();
	expect(request).toHaveBeenCalledWith("agent_spawn.status", { schemaVersion: 1, operationId }, { kind: "exact", authority: routeAuthority });
	expect(flush).toHaveBeenCalledOnce();
	expect(mocks.complete).not.toHaveBeenCalled();
});

it("recovers a Run started by another computer without assigning its lead here", async () => {
	const { deliver, agentId } = await backgroundRun("local", {
		parentClient: { clientId: "another-computer", agentId: "lead" },
	});
	await deliver();
	expect(useStore.getState().agents.map(({ id, runParent }) => [id, runParent])).toEqual([[agentId, undefined]]);
});

it("ignores a late event for another generation of the same session", async () => {
	const { deliver, request, flush, generation } = await backgroundRun();
	await deliver({ generation: { ...generation, terminalEpoch: "earlier" } });
	expect(request).not.toHaveBeenCalled();
	expect(useStore.getState().agents).toEqual([]);
	expect(flush).not.toHaveBeenCalled();
	expect(mocks.complete).not.toHaveBeenCalled();
});

it("still registers and acknowledges a claimed request without another backend lookup", async () => {
	const { deliver, inspect, request, flush, agentId, sessionId, project } = await backgroundRun();
	mocks.claim.mockResolvedValue(true);
	await deliver({ projectPath: project.path });
	expect(inspect).not.toHaveBeenCalled();
	expect(request).not.toHaveBeenCalled();
	expect(flush).toHaveBeenCalledOnce();
	expect(mocks.complete).toHaveBeenCalledWith("expired", { ok: true, agent: { agentId, sessionId } }, "agent.run-background");
});

it("does not inspect a remote route for a late local registration", async () => {
	const { deliver, resolveRoute, inspect, request } = await backgroundRun("moved");
	resolveRoute.mockResolvedValue(testDureBackendRouteAuthority("other", "1", "moved"));
	await deliver();
	expect(resolveRoute).toHaveBeenCalledWith("moved");
	expect(inspect).not.toHaveBeenCalled();
	expect(request).not.toHaveBeenCalled();
});

it("recovers a late SSH background registration without trusting a remote receipt's parent (#5008)", async () => {
	const sshHost = { id: "host-build", name: "build", host: "backend.example.test", port: 22, user: "dure" } as const;
	const project = { id: "ssh-project", kind: "ssh", sshHostId: sshHost.id, path: "/srv/repo", name: "repo", isRepo: true } as const;
	const { deliver, resolveRoute, inspect, request, flush, agentId, sessionId, operationId, generation } = await backgroundRun("build-box", {
		parentClient: { clientId: "this-computer", agentId: "lead" },
	});
	const sshRoute = testDureBackendRouteAuthority("remote-backend", "1", "build-box");
	useStore.setState({ projects: [project], sshHosts: [sshHost as never], agents: [] });
	resolveRoute.mockResolvedValue(sshRoute);
	inspect.mockResolvedValue({
		state: "stable", backend: sshRoute.backend, routeAuthority: sshRoute, backendProfileId: "build-box",
		interactionProfile: "native_cli", providerId: "codex", agentId, sessionId, workspaceId: "workspace-late",
		stopFence: generation, executionProfile: { kind: "provider_default" }, providerConversationRef: null,
		launchSelection: { model: null, effort: null, permissionMode: "default" },
		selectionRevision: 1, launchIdempotencyKey: null,
		projectionContext: {
			schemaVersion: 1, identity: { kind: "registered" }, agent: { agentId, workspaceId: "workspace-late", providerId: "codex" },
			project: { projectId: "backend-project", rootPath: project.path },
			workspace: { workspaceId: "workspace-late", projectId: "backend-project", rootPath: project.path },
		},
	});
	request.mockResolvedValue({
		routeAuthority: sshRoute, backend: sshRoute.backend,
		result: { schemaVersion: 1, receipt: {
			schemaVersion: 1, operationId, state: "succeeded",
			plan: { operationId, agentId, workspaceId: "workspace-late", authority: { projectId: "backend-project", backendId: "remote-backend" },
				launch: { interactionProfile: "native_cli", sessionId },
				request: { agentName: "worker", providerId: "codex", worktree: { kind: "project_root" }, parentAgent: { agentId: "spoofed-local-lead" } } },
			completed: [
				{ stage: "worktree", attempt: 1, evidence: { stage: "worktree", workspace_id: "workspace-late", disposition: "adopted_existing" } },
				{ stage: "runtime_launch", attempt: 1, evidence: { stage: "runtime_launch", session: { sessionId, workspaceId: "workspace-late", providerId: "codex", ...generation } } },
			],
		} },
	});
	vi.spyOn(remoteHmux, "resolveRemoteHmuxStandaloneController").mockResolvedValue({
		session: { sessionId, workspaceId: "workspace-late", providerId: "codex", ...generation },
	} as never);
	await deliver({
		source: "ssh", hostId: "build-box", remote: { host: "backend.example.test", port: 22, user: "dure" },
	});
	expect(useStore.getState().agents).toMatchObject([{
		id: agentId,
		name: "worker",
		sessionId,
		projectId: project.id,
		worktreePath: project.path,
		canonicalSpawn: { operationId, backendProfileId: "build-box" },
		runtimeBinding: { source: "ssh", hostId: sshHost.id, backendProfileId: "build-box" },
	}]);
	expect(useStore.getState().agents[0]?.runParent).toBeUndefined();
	expect(flush).toHaveBeenCalledOnce();
});

it("preserves typed presentation error codes on background registration refusal (#5008)", async () => {
	const { deliver } = await backgroundRun("build-box");
	useStore.setState({ sshHosts: [], agents: [] });
	mocks.claim.mockResolvedValue(true);
	await deliver({
		source: "ssh", hostId: "build-box", remote: { host: "backend.example.test", port: 22, user: "dure" },
		projectPath: "/srv/repo",
	});
	expect(mocks.complete).toHaveBeenCalledWith(
		"expired",
		expect.objectContaining({ ok: false, error: expect.objectContaining({ code: "client_backend_host_unmapped" }) }),
		"agent.run-background",
	);
});

it("refuses late SSH recovery when the profile moved to another server (#5008)", async () => {
	const { deliver, resolveRoute, inspect, request } = await backgroundRun("build-box");
	const moved = testDureBackendRouteAuthority("other-backend", "1", "build-box");
	resolveRoute.mockResolvedValue({
		...moved,
		target: { source: "ssh", hostId: "build-box", remote: { host: "other.example.test", port: 22, user: "dure" } },
	});
	await deliver({
		source: "ssh", hostId: "build-box", remote: { host: "backend.example.test", port: 22, user: "dure" },
	});
	expect(resolveRoute).toHaveBeenCalledWith("build-box");
	expect(inspect).not.toHaveBeenCalled();
	expect(request).not.toHaveBeenCalled();
});
