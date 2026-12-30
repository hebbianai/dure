// @vitest-environment jsdom

import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useHubProviderMove } from "./useHubProviderMove";
import { useHubSessionAccount } from "./useHubSessionAccount";

const mocks = vi.hoisted(() => ({
	handlers: new Map<string, (event: { payload: unknown }) => void>(),
	report: vi.fn(), client: vi.fn(), inspect: vi.fn(), transitionAtRest: vi.fn(), registry: vi.fn(),
}));
vi.mock("@/lib/workspace/window/windows", () => ({ isMainWindow: () => true }));
vi.mock("@tauri-apps/api/event", () => ({
	listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
		mocks.handlers.set(name, handler);
		return () => mocks.handlers.delete(name);
	},
}));
vi.mock("@/lib/ipc/system", () => ({ hubSessionAccountResult: mocks.report, hubProviderMoveResult: mocks.report }));
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<object>()), createAccountRecoveryClient: mocks.registry,
}));
vi.mock("@/lib/ipc/dureProjectAccounts", async (original) => ({
	...(await original<object>()), readProjectAccounts: async () => null,
}));
vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => ({
	...(await original<object>()), createDureAgentRuntimeClient: mocks.client,
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()), resolveSelectedDureBackendRouteAuthority: async (id: string) => testDureBackendRouteAuthority(id, "one", id),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<object>()), listDureBackendProfilesIfAny: async () => useBackendCompatibilityStore.getState().profiles,
}));
vi.mock("@/lib/agents/agentRuntimeStoreProjector", async (original) => ({
	...(await original<object>()), projectAgentRuntimeTransition: () => ({ selectionRevision: 1 }),
}));

const local = managedAgentFixture({ provider: "claude" });
const remote = managedAgentFixture({
	provider: "claude", sessionId: "remote-session", projectId: "remote",
	runtimeBinding: {
		schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: "server",
		sessionId: "remote-session", workspaceId: "ws", backendProfileId: "server",
		createIdempotencyKey: "create", commandBridgeNonce: "nonce", credentialId: "work",
	},
});
const routeAuthority = testDureBackendRouteAuthority("server", "one", "server");
const change = (choice: AgentRuntimeAtRestV1["choice"]) => ({
	changeId: "waiting", choice, askedRevision: 1, askedAtMs: 1, deadlineMs: 2,
});

function setup(atRest?: AgentRuntimeAtRestV1) {
	useStore.setState({
		agents: [local, { ...remote, atRest }],
		projects: [{ id: "remote", kind: "ssh", sshHostId: "server", name: "Dev", path: "/dev", isRepo: true }],
		agentActivity: { [local.id]: "working" },
		sessionAgentRuntimeState: {
			[remote.sessionId]: {
				terminalEpoch: "terminal-1", revision: "4", observedThroughOutputSeq: "9",
				lifecycle: "running", activity: "waiting", attention: "none", source: "provider_event",
			},
		},
	});
	useAgentAttention.setState({ displayStates: { [local.id]: "limit" } });
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("server", "ssh")] });
	mocks.inspect.mockResolvedValue({
		state: "stable", agentId: remote.id, providerId: "claude", backendProfileId: "server", routeAuthority,
		interactionProfile: "native_cli", sessionId: remote.sessionId, selectionRevision: 1, providerConversationRef: null,
		launchSelection: { permissionMode: "default" }, executionProfile: { kind: "provider_default" }, atRest,
	});
	mocks.client.mockReturnValue({ inspect: mocks.inspect, inspectExact: mocks.inspect, transitionAtRest: mocks.transitionAtRest });
	mocks.registry.mockReturnValue({
		get: async (providerId: string) => ({
			profiles: [{ schemaVersion: 1, providerId, referenceId: "work", credentialGeneration: "gen" }],
			policy: null, agentRan: null, logins: null, defaultProviderIdentity: "user",
		}),
	});
	mocks.transitionAtRest.mockResolvedValue({ kind: "waits", atRest: undefined });
}

beforeEach(() => {
	vi.clearAllMocks();
	setup();
	renderHook(() => { useHubSessionAccount(); useHubProviderMove(); });
});
afterEach(cleanup);

async function send(event: string, request: object) {
	mocks.handlers.get(`hub://${event}`)!({ payload: {
		session_id: remote.sessionId, request_id: "question", answer_within_ms: 16000, ...request,
	} });
	await vi.waitFor(() => expect(mocks.report).toHaveBeenCalledOnce());
	return mocks.report.mock.calls[0][1];
}

const press = (wish: object) => ({ press: { agent_id: remote.id, action_id: "press", wish } });

it("describes the named session even when the shared display shows the other agent's limit", async () => {
	const reply = await send("provider-move", {});
	expect(reply).toMatchObject({ session_id: remote.sessionId, offer: { after: "waits_for_message" } });
});

it("does not ask the selected backend about a direct SSH session's Cancel", async () => {
	const binding = remote.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1") throw new Error("expected a managed session");
	useStore.setState({ agents: [{ ...remote, runtimeBinding: { ...binding, backendProfileId: undefined } }] });
	await send("provider-move", press({ kind: "cancel", change_id: "waiting" }));
	expect(mocks.client).not.toHaveBeenCalled();
	expect(mocks.transitionAtRest).not.toHaveBeenCalled();
});

it.each([
	["session-account", { switch: { action_id: "switch", account_id: null } }, undefined],
	["session-account", { switch: { action_id: "stay", account_id: "work" } }, change({ account: { id: null } })],
	["provider-move", press({ kind: "move", from_provider: "claude", to_provider: "codex", account_id: null }), undefined],
	["provider-move", press({ kind: "cancel", change_id: "waiting" }), change({ moveTo: { providerId: "codex", account: { id: null } } })],
] as const)("routes %s through the credential and runtime actions to the session's backend (%#)", async (event, request, waiting) => {
	setup(waiting);
	const reply = await send(event, request);
	expect(mocks.transitionAtRest, JSON.stringify(reply)).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
		agentId: remote.id, routeAuthority, atRest: waiting ? { replaces: waiting.changeId } : {},
	}));
	expect(mocks.client.mock.calls.map(([options]) => options.profileId)).toEqual(expect.arrayContaining(["server"]));
	expect(mocks.client).not.toHaveBeenCalledWith({ profileId: "local" });
	expect(mocks.registry).not.toHaveBeenCalledWith("local");
	expect(useStore.getState().agents[0]).toBe(local);
});
