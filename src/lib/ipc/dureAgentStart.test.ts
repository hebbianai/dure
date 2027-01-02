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
	it("previews a level with both overrides and returns the exact list revision the host used", async () => {
		const login = { kind: "credential_reference", reference_id: "work", credential_generation: "g1" } as const;
		const workLevel = { kind: "medium", providerId: "codex", executionProfile: login } as const;
		const question = {
			workLevel, effort: "high", permissionOverride: "require_approvals",
			projectId: "proj-a", interactionPreference: "native_cli",
		} as const;
		const picked = { kind: "medium", levelRevision: 3, reason: "override", effort: "high" };
		const result = {
			schemaVersion: 1, providerId: "codex", executionProfile: login,
			providerNotice: { reason: "room", window: "weekly", leftPercent: 72, workLevel: picked },
			model: "opaque-id", effort: "high", levelRevision: 3,
		};
		const invoke = vi.fn(async () => response(result));
		const client = createAgentStartClient(invoke);
		await expect(client.suggestWorkLevel(question, authority)).resolves.toEqual({
			provider: "codex", profile: login, levelRevision: 3,
			model: "opaque-id", effort: "high", notice: result.providerNotice,
		});
		expect(invoke).toHaveBeenCalledWith("dure_backend_request", expect.objectContaining({
			operation: "agent_spawn.suggest_provider",
			body: { schemaVersion: 1, providerId: "auto", hasSetupCommand: false, ...question },
		}));
		for (const changed of [
			{ providerId: "claude" }, { model: undefined }, { levelRevision: 2 }, { effort: "low" },
			{ model: "bad\nmodel" }, { providerNotice: result.providerNotice.workLevel },
			{ providerNotice: { ...result.providerNotice, workLevel: { ...picked, reason: "fixed" } } },
			{ executionProfile: { ...login, credential_generation: "g2" } },
			{ providerNotice: { ...result.providerNotice, workLevel: { ...picked, kind: "easy" } } },
		]) {
			const other = createAgentStartClient(async () => response({ ...result, ...changed }));
			await expect(other.suggestWorkLevel(question, authority)).rejects.toThrow();
		}
		await expect(client.suggestWorkLevel({ ...question, workLevel: { ...workLevel, levelRevision: 4 } }, authority)).rejects.toThrow();
	});

	it.each([
		{ name: "a future reason", extra: { reason: "saved_capacity_v2" } },
		{ name: "a future key", extra: { allocation: { version: 2 } } },
	])("accepts $name in an effort notice without relaxing the requested effort", async ({ extra }) => {
		const question = { workLevel: { kind: "easy" }, permissionOverride: "require_approvals" } as const;
		const decision = { kind: "easy", levelRevision: 2, effort: "medium", reason: "fixed", ...extra };
		const result = {
			schemaVersion: 1, providerId: "codex", executionProfile: { kind: "provider_default" },
			model: "fixture", effort: "medium", levelRevision: 2,
			providerNotice: { reason: "only_login", workLevel: decision },
		};
		const client = createAgentStartClient(async () => response(result));
		await expect(client.suggestWorkLevel(question, authority)).resolves.toMatchObject({
			model: "fixture", effort: "medium", levelRevision: 2,
		});
		await expect(client.suggestWorkLevel({ ...question, effort: "medium" }, authority)).rejects.toThrow();
		for (const reason of ["override", "bad code", "", null]) {
			const other = createAgentStartClient(async () => response({
				...result, providerNotice: { reason: "only_login", workLevel: { ...decision, reason } },
			}));
			await expect(other.suggestWorkLevel(question, authority)).rejects.toThrow();
		}
	});

	it("does not retry a work level without its project or the required capabilities", async () => {
		const invoke = vi.fn().mockRejectedValue({
			code: "backend_transport_capability_missing",
			message: "missing capability",
			details: { capability: "project_accounts.v1" },
		});
		const client = createAgentStartClient(invoke);
		await expect(client.suggestWorkLevel({
			workLevel: { kind: "hard" }, projectId: "proj-a", permissionOverride: "require_approvals",
		}, authority)).rejects.toThrow();
		expect(invoke).toHaveBeenCalledOnce();
		await expect(client.suggestWorkLevel({
			workLevel: { kind: "easy", executionProfile: { kind: "provider_default" } },
			permissionOverride: "require_approvals",
		}, authority)).rejects.toThrow();
		expect(invoke).toHaveBeenCalledOnce();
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

it("marks only a confirmed New start as the person's own press", async () => {
	const invoke = vi.fn(async (_command: string, _args: Record<string, unknown>) => response({ schemaVersion: 1 }));
	const client = createAgentStartClient(invoke);
	const cloud = { ...body, attachments: [], worktree: { kind: "cloud" } };
	await client.start(cloud, authority);
	await client.start({ ...cloud, confirmedPromptDigest: `sha256:${"a".repeat(64)}` }, authority);
	expect(invoke.mock.calls[0][1]).not.toHaveProperty("inputOrigin");
	expect(invoke.mock.calls[1][1].inputOrigin).toBe("person");
});
