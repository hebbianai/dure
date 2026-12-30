import { describe, expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	type AgentStartRequestV1,
	createAgentStartClient,
} from "./dureAgentStart";

const authority = testDureBackendRouteAuthority(
	"backend-1",
	"generation-1",
	"server-1",
);
const body: AgentStartRequestV1 = {
	schemaVersion: 1,
	idempotencyKey: "new-note-1",
	note: "Review this note",
	attachments: ["/saved/note.txt"],
	place: { kind: "no_project" },
	providerId: "codex",
};
const response = (result: Record<string, unknown>) => ({
	schemaVersion: 1,
	backendId: authority.backend.id,
	backendGeneration: authority.backend.generation,
	routeAuthority: authority,
	result,
});

describe("shared New transport", () => {
	it("sends one start on the exact selected route, retaining the backend receipt", async () => {
		const result = {
			schemaVersion: 1,
			receipt: { state: "retry_required" },
			conversation: null,
		};
		const invoke = vi.fn(async () => response(result));
		const reply = await createAgentStartClient(invoke).start(body, authority);
		expect(reply.result).toEqual(result);
		expect(invoke).toHaveBeenCalledTimes(1);
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.start",
				body,
				route: { kind: "exact", authority },
			}),
		);
	});
	it("never falls back or starts again after a lost response", async () => {
		const invoke = vi.fn(async () => {
			throw new Error("Offline");
		});
		await expect(
			createAgentStartClient(invoke).start(body, authority),
		).rejects.toThrow();
		expect(invoke).toHaveBeenCalledTimes(1);
		expect(invoke.mock.calls[0]).toEqual([
			"dure_backend_request",
			expect.objectContaining({ operation: "agent_spawn.start" }),
		]);
	});
	it("rejects an answer from another backend generation", async () => {
		const invoke = vi.fn(async () => ({
			...response({ schemaVersion: 1 }),
			backendGeneration: "other",
		}));
		await expect(
			createAgentStartClient(invoke).start(body, authority),
		).rejects.toThrow();
	});
	it("asks only the selected host for a provider, without a note or start key", async () => {
		const result = {
			schemaVersion: 1,
			providerId: "codex",
			executionProfile: { kind: "provider_default" },
			providerNotice: { reason: "room", window: "weekly", leftPercent: 72 },
		};
		const invoke = vi.fn(async () => response(result));
		const reply = await createAgentStartClient(invoke).suggestProvider(
			"require_approvals",
			authority,
		);
		expect(reply).toEqual({ provider: "codex", profile: result.executionProfile, notice: result.providerNotice });
		expect(invoke).toHaveBeenCalledOnce();
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.suggest_provider",
				body: {
					schemaVersion: 1,
					permissionOverride: "require_approvals",
					hasSetupCommand: false,
				},
				route: { kind: "exact", authority },
			}),
		);
	});
	it("sends projectId on suggestProvider and falls back without projectId when project_accounts.v1 is missing", async () => {
		const result = {
			schemaVersion: 1,
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerNotice: { reason: "only_login" },
		};
		const invoke = vi
			.fn()
			.mockRejectedValueOnce({
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: "project_accounts.v1" },
			})
			.mockResolvedValueOnce(response(result));
		const reply = await createAgentStartClient(invoke).suggestProvider(
			"auto_edit",
			authority,
			"proj-a",
		);
		expect(reply).toEqual({ provider: "claude", profile: result.executionProfile, notice: result.providerNotice });
		expect(invoke).toHaveBeenCalledTimes(2);
		expect(invoke).toHaveBeenNthCalledWith(
			1,
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.suggest_provider",
				body: {
					schemaVersion: 1,
					permissionOverride: "auto_edit",
					hasSetupCommand: false,
					projectId: "proj-a",
				},
			}),
		);
		expect(invoke).toHaveBeenNthCalledWith(
			2,
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.suggest_provider",
				body: {
					schemaVersion: 1,
					permissionOverride: "auto_edit",
					hasSetupCommand: false,
				},
			}),
		);
	});
	it("leaves a timed-out suggestion unanswered without retry or start", async () => {
		const invoke = vi.fn(async () => {
			throw new Error("Timed out");
		});
		await expect(
			createAgentStartClient(invoke).suggestProvider("auto_edit", authority),
		).rejects.toThrow();
		expect(invoke).toHaveBeenCalledOnce();
	});
	it("reads the backend-owned suggestion without any start or client naming rule", async () => {
		const invoke = vi.fn(async () =>
			response({ schemaVersion: 1, name: "backend-name-3" }),
		);
		await expect(
			createAgentStartClient(invoke).suggestName("한글 note", authority),
		).resolves.toBe("backend-name-3");
		expect(invoke).toHaveBeenCalledTimes(1);
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.suggest_name",
				body: { schemaVersion: 1, note: "한글 note" },
				route: { kind: "exact", authority },
			}),
		);
	});
	it("rejects malformed suggestions instead of inventing a name", async () => {
		const invoke = vi.fn(async () => response({ schemaVersion: 1, name: "" }));
		await expect(
			createAgentStartClient(invoke).suggestName("note", authority),
		).rejects.toMatchObject({ code: "agent_run_receipt_invalid" });
	});
	it("reads recovery for the same key without applying a start", async () => {
		const invoke = vi.fn(async () =>
			response({ schemaVersion: 1, receipt: null }),
		);
		await createAgentStartClient(invoke).status(body.idempotencyKey, authority);
		expect(invoke).toHaveBeenCalledOnce();
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.status",
				body: {
					schemaVersion: 1,
					idempotencyKey: body.idempotencyKey,
					includeStart: true,
				},
				route: { kind: "exact", authority },
			}),
		);
	});
});

it("checks the suggested model group and sends a terminal preference explicitly", async () => {
	const result = {
		schemaVersion: 1, providerId: "antigravity", executionProfile: { kind: "provider_default" },
		providerNotice: { reason: "room", window: "weekly", leftPercent: 72 },
	};
	const profile = { kind: "credential_reference", reference_id: "one", credential_generation: "gen-1" };
	const invoke = vi.fn(async () => response(result));
	const client = createAgentStartClient(invoke);
	invoke.mockResolvedValueOnce(response({ ...result, providerId: "kimi", executionProfile: profile }));
	await expect(client.suggestProvider("require_approvals", authority, undefined, "native_cli")).rejects.toThrow();
	invoke.mockResolvedValueOnce(response({ ...result, model: "gemini-model" }));
	await expect(client.suggestProvider("require_approvals", authority, undefined, "native_cli")).rejects.toThrow();
	invoke.mockResolvedValueOnce(response({ ...result, model: "gemini-model", executionProfile: profile }));
	await expect(client.suggestProvider("require_approvals", authority, undefined, "native_cli")).resolves.toMatchObject({
		provider: "antigravity", profile,
	});
	await expect(client.suggestProvider("require_approvals", authority, undefined, "native_cli")).rejects.toThrow();
	expect(invoke).toHaveBeenCalledWith("dure_backend_request", expect.objectContaining({
		operation: "agent_spawn.suggest_provider",
		route: { kind: "exact", authority },
		body: { schemaVersion: 1, permissionOverride: "require_approvals",
			interactionPreference: "native_cli", hasSetupCommand: false },
	}));
});
