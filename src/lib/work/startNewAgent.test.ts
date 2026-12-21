import { beforeEach, describe, expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	startNewAgent,
	suggestNewAgentName,
	type StartNewAgentRequest,
} from "./startNewAgent";

const fixture = vi.hoisted(() => ({
	request: vi.fn(),
	route: vi.fn(),
	save: vi.fn(),
	credential: vi.fn(),
	open: vi.fn(),
	projects: [] as { id: string; path: string }[],
}));
vi.mock("@/store", () => ({
	useStore: { getState: () => ({ projects: fixture.projects, accounts: [] }) },
}));
vi.mock("@/lib/agents/projectBackend", () => ({
	resolveProjectBackend: fixture.route,
}));
vi.mock("@/lib/ipc", () => ({ saveQuickDispatchAttachments: fixture.save }));
vi.mock("@/lib/files/sessionFileTransfer", () => ({
	saveSessionFiles: fixture.save,
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({ openWith: fixture.open }),
}));
vi.mock("@/lib/agents/agentRuntimeCredentialSwitch", () => ({
	resolveAgentRuntimeCredentialPreparation: () => fixture.credential,
}));
vi.mock("@/lib/ipc/dureAgentStart", () => ({
	createAgentStartClient: () => ({
		start: (body: unknown, authority: unknown) =>
			fixture.request("agent_spawn.start", body, { kind: "exact", authority }),
		suggestName: async (note: string, authority: unknown) =>
			(
				await fixture.request(
					"agent_spawn.suggest_name",
					{ schemaVersion: 1, note },
					{ kind: "exact", authority },
				)
			).result.name,
	}),
}));

const route = testDureBackendRouteAuthority("backend-1", "generation-1");
const request = (
	patch: Partial<StartNewAgentRequest> = {},
): StartNewAgentRequest => ({
	requestId: crypto.randomUUID(),
	body: "Please review this",
	files: [],
	projectId: null,
	hostId: null,
	provider: "codex",
	accountId: null,
	model: null,
	effort: null,
	permission: "inherit",
	name: null,
	reportsTo: null,
	...patch,
});
const response = (patch: Record<string, unknown> = {}) => ({
	backend: route.backend,
	routeAuthority: route,
	result: {
		schemaVersion: 1,
		receipt: {
			schemaVersion: 1,
			operationId: "start-1",
			state: "succeeded",
			terminalCode: null,
			recovery: { kind: "none", error_code: null },
			plan: {
				agentId: "agent-1",
				request: { agentName: "review-3" },
				authority: {
					backendId: route.backend.id,
					backendGeneration: route.backend.generation,
				},
			},
			...patch,
		},
		place: { kind: "no_project", path: "/owned/agent-1" },
		conversation: { conversation: "dm-1", seq: 1 },
	},
});
beforeEach(() => {
	vi.clearAllMocks();
	fixture.projects = [];
	fixture.route.mockResolvedValue(route);
	fixture.credential.mockResolvedValue({ kind: "provider_default" });
	fixture.save.mockResolvedValue(["/saved/note.txt"]);
	fixture.open.mockResolvedValue({
		conversation: "dm-1",
		principal: "agent-1",
	});
	fixture.request.mockResolvedValue(response());
});

describe("New's shared start adapter", () => {
	it("uses one start operation for No project, with backend naming and workspace defaults", async () => {
		const sent = request();
		const result = await startNewAgent(sent);
		expect(fixture.request).toHaveBeenCalledTimes(1);
		expect(fixture.request).toHaveBeenCalledWith(
			"agent_spawn.start",
			{
				schemaVersion: 1,
				idempotencyKey: sent.requestId,
				note: sent.body,
				attachments: [],
				place: { kind: "no_project" },
				providerId: "codex",
				executionProfile: { kind: "provider_default" },
			},
			{ kind: "exact", authority: route },
		);
		expect(result).toMatchObject({
			agentId: "agent-1",
			name: "review-3",
			conversation: "dm-1",
		});
		expect(fixture.open).toHaveBeenCalledWith("local", "agent-1");
	});
	it("keeps the exact route, note, key and saved file references after a lost response", async () => {
		fixture.request.mockRejectedValueOnce(new Error("Response lost"));
		const sent = request({
			files: [
				{
					fileName: "note.txt",
					dataB64: "YQ==",
					bytes: 1,
					mediaType: "text/plain",
				},
			],
		});
		await expect(startNewAgent(sent)).rejects.toThrow("Response lost");
		fixture.route.mockRejectedValue(new Error("The selected route changed"));
		await startNewAgent(sent);
		expect(fixture.request.mock.calls[1]).toEqual(
			fixture.request.mock.calls[0],
		);
		expect(fixture.route).toHaveBeenCalledTimes(1);
		expect(fixture.credential).toHaveBeenCalledTimes(1);
		expect(fixture.save).toHaveBeenCalledTimes(1);
		expect(fixture.request.mock.calls[0]?.[1].attachments).toEqual([
			"/saved/note.txt",
		]);
	});
	it("passes an exact folder and explicit parent and never derives a branch from the name", async () => {
		fixture.projects = [{ id: "app-project", path: "/work/cedar" }];
		await startNewAgent(
			request({
				projectId: "app-project",
				name: "edited",
				reportsTo: "lead-1",
			}),
		);
		const body = fixture.request.mock.calls[0]?.[1];
		expect(body).toMatchObject({
			place: { kind: "folder", path: "/work/cedar" },
			name: "edited",
			parentClaim: { agentId: "lead-1" },
		});
		expect(body).not.toHaveProperty("worktree");
	});
	it("retains a valid non-success receipt and its stage evidence for the same retry", async () => {
		fixture.request.mockResolvedValueOnce(
			response({
				state: "retry_required",
				recovery: {
					kind: "retry_required",
					stage: "runtime_create",
					error_code: "provider_missing",
					error_detail: "Install the provider here.",
				},
			}),
		);
		const sent = request();
		await expect(startNewAgent(sent)).rejects.toMatchObject({
			code: "agent_run_stage_failed",
			details: {
				idempotencyKey: sent.requestId,
				stage: "runtime_create",
				errorCode: "provider_missing",
				detail: "Install the provider here.",
			},
		});
		expect(fixture.open).not.toHaveBeenCalled();
		await startNewAgent(sent);
		expect(fixture.request.mock.calls[1]).toEqual(
			fixture.request.mock.calls[0],
		);
	});
	it("rejects a receipt from another backend without opening a conversation", async () => {
		fixture.request.mockResolvedValue(
			response({
				plan: {
					agentId: "agent-1",
					request: { agentName: "review" },
					authority: {
						backendId: "elsewhere",
						backendGeneration: "generation-1",
					},
				},
			}),
		);
		await expect(startNewAgent(request())).rejects.toMatchObject({
			code: "agent_run_receipt_invalid",
		});
		expect(fixture.open).not.toHaveBeenCalled();
	});
	it("reads the suggested name on the selected backend without preparing a start", async () => {
		fixture.request.mockResolvedValue({
			result: { schemaVersion: 1, name: "chosen-by-backend" },
		});
		await expect(suggestNewAgentName("한글 note", "server-1")).resolves.toBe(
			"chosen-by-backend",
		);
		expect(fixture.route).toHaveBeenCalledWith({
			kind: "ssh",
			sshHostId: "server-1",
		});
		expect(fixture.request).toHaveBeenCalledWith(
			"agent_spawn.suggest_name",
			{ schemaVersion: 1, note: "한글 note" },
			{ kind: "exact", authority: route },
		);
		expect(fixture.credential).not.toHaveBeenCalled();
		expect(fixture.open).not.toHaveBeenCalled();
	});
});
