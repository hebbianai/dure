import { beforeEach, describe, expect, it, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	authorizeManualMoveOutsideProjectAccounts,
	clearProjectAccounts,
	isProjectAccountsMoveWidens,
	isProjectAccountsNoKey,
	isProjectAccountsNotAllowed,
	listProjectAccounts,
	listAccountKeeps,
	saveAccountKeep,
	PROJECT_ACCOUNTS_CAPABILITY,
	PROJECT_ACCOUNTS_MOVE_WIDENS_CODE,
	PROJECT_ACCOUNTS_NO_KEY_CODE,
	PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
	PROJECT_ACCOUNTS_OTHER_APP_CODE,
	projectAccountsGoesByOtherApp,
	readProjectAccounts,
	runWithManualMoveOverride,
	saveProjectAccounts,
} from "@/lib/ipc/dureProjectAccounts";

const tauri = vi.hoisted(() => ({
	invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
	invoke: tauri.invoke,
}));

function capabilityMissing(capability: string) {
	return new DureBackendRequestError(
		"backend_transport_capability_missing",
		"missing",
		{
			kind: "operation",
			disposition: "terminal",
		},
		{ capability },
	);
}

describe("dureProjectAccounts", () => {
	beforeEach(() => {
		tauri.invoke.mockReset();
	});

	it("hides keeps on older hosts and sends revocations through the same main-window commands", async () => {
		const invoke = vi
			.fn()
			.mockRejectedValue(capabilityMissing("account_keeps.v1"));
		expect(await listAccountKeeps("local", invoke)).toBeNull();
		const account = {
			providerId: "claude",
			accountId: "work",
			providerIdentity: "u",
		};
		await saveAccountKeep("local", account, ["notes"]);
		expect(tauri.invoke).toHaveBeenCalledWith("account_keep_set", {
			account,
			projectIds: ["notes"],
		});
		await saveAccountKeep("ssh", account, [], true);
		expect(tauri.invoke).toHaveBeenCalledWith("server_account_keep_set", {
			profileId: "ssh",
			account,
			projectIds: [],
			replace: true,
		});
	});

	it("returns null from readProjectAccounts and listProjectAccounts when capability is missing", async () => {
		const invoke = vi
			.fn()
			.mockRejectedValue(capabilityMissing(PROJECT_ACCOUNTS_CAPABILITY));
		await expect(readProjectAccounts("local", "proj-a", invoke)).resolves.toBeNull();
		await expect(listProjectAccounts("local", invoke)).resolves.toBeNull();
	});

	it("parses readProjectAccounts and listProjectAccounts payloads", async () => {
		const route = testDureBackendRouteAuthority("local", "gen-1", "local");
		const envelope = (result: Record<string, unknown>) => ({
			schemaVersion: 1,
			backendId: route.backend.id,
			backendGeneration: route.backend.generation,
			routeAuthority: route,
			result,
		});
		const invoke = vi.fn().mockResolvedValueOnce(
			envelope({
				schemaVersion: 1,
				projectId: "proj-a",
				restricted: true,
				accounts: [
					{
						providerId: "claude",
						accountId: "acct-work",
						providerIdentity: "acct-uuid:org-uuid",
					},
				],
				outsideAgents: [
					{
						agentId: "agent-1",
						displayName: "Helper",
						providerId: "claude",
						accountId: "acct-personal",
					},
				],
				updatedAtMs: 1234,
			}),
		);
		const detail = await readProjectAccounts("local", "proj-a", invoke);
		expect(detail).toEqual({
			projectId: "proj-a",
			restricted: true,
			accounts: [
				{
					providerId: "claude",
					accountId: "acct-work",
					providerIdentity: "acct-uuid:org-uuid",
				},
			],
			outsideAgents: [
				{
					agentId: "agent-1",
					displayName: "Helper",
					providerId: "claude",
					accountId: "acct-personal",
				},
			],
			updatedAtMs: 1234,
		});

		const listInvoke = vi.fn().mockResolvedValueOnce(
			envelope({
				schemaVersion: 1,
				projects: [
					{
						projectId: "proj-a",
						restricted: true,
						accounts: [{ providerId: "codex", accountId: "work" }],
						updatedAtMs: 456,
					},
				],
				unreadable: [{ fileName: "bad.json", error: "corrupt" }],
			}),
		);
		const listed = await listProjectAccounts("local", listInvoke);
		expect(listed).toEqual({
			projects: [
				{
					projectId: "proj-a",
					restricted: true,
					accounts: [{ providerId: "codex", accountId: "work" }],
					updatedAtMs: 456,
				},
			],
			unreadable: [{ fileName: "bad.json", error: "corrupt" }],
		});
	});

	it("routes saveProjectAccounts and clearProjectAccounts to local or signed server commands", async () => {
		tauri.invoke.mockResolvedValue(undefined);
		await saveProjectAccounts("local", "proj-a", [
			{ providerId: "claude", accountId: "work", providerIdentity: "id-1" },
		]);
		expect(tauri.invoke).toHaveBeenCalledWith("project_accounts_set", {
			projectId: "proj-a",
			accounts: [
				{ providerId: "claude", accountId: "work", providerIdentity: "id-1" },
			],
		});

		await clearProjectAccounts("local", "proj-a");
		expect(tauri.invoke).toHaveBeenCalledWith("project_accounts_clear", {
			projectId: "proj-a",
		});

		await saveProjectAccounts("box", "proj-b", [], true);
		expect(tauri.invoke).toHaveBeenCalledWith("server_project_accounts_set", {
			profileId: "box",
			projectId: "proj-b",
			accounts: [],
			replace: true,
		});

		await clearProjectAccounts("box", "proj-b", true);
		expect(tauri.invoke).toHaveBeenCalledWith("server_project_accounts_clear", {
			profileId: "box",
			projectId: "proj-b",
			replace: true,
		});
	});

	it("mints local permits locally and signs remote manual moves with auto key install on no_key", async () => {
		tauri.invoke.mockResolvedValueOnce("tok-123");
		const localProof = await authorizeManualMoveOutsideProjectAccounts(
			"local",
			"agent-1",
			{ kind: "account", providerId: "claude", accountId: "personal" },
		);
		expect(localProof).toEqual({ kind: "local_permit", token: "tok-123" });

		tauri.invoke
			.mockResolvedValueOnce({ atMs: 100, key: "k1", signature: "s1" })
			.mockResolvedValueOnce({ atMs: 101, key: "k1", signature: "s2" });
		const run = vi
			.fn()
			.mockRejectedValueOnce({ code: PROJECT_ACCOUNTS_NO_KEY_CODE })
			.mockResolvedValueOnce("moved");
		const result = await runWithManualMoveOverride(
			"box",
			"agent-1",
			{ kind: "project", projectId: "proj-b" },
			run,
		);
		expect(result).toBe("moved");
		expect(tauri.invoke).toHaveBeenNthCalledWith(
			2,
			"server_project_accounts_sign_move",
			{
				profileId: "box",
				agentId: "agent-1",
				target: { kind: "project", projectId: "proj-b" },
				installKey: false,
				replace: false,
			},
		);
		expect(tauri.invoke).toHaveBeenNthCalledWith(
			3,
			"server_project_accounts_sign_move",
			{
				profileId: "box",
				agentId: "agent-1",
				target: { kind: "project", projectId: "proj-b" },
				installKey: true,
				replace: false,
			},
		);
		expect(run).toHaveBeenCalledTimes(2);
	});

	it("detects project-accounts error codes across direct errors and wrapped refusals", () => {
		expect(
			isProjectAccountsNotAllowed({ code: PROJECT_ACCOUNTS_NOT_ALLOWED_CODE }),
		).toBe(true);
		expect(
			isProjectAccountsNotAllowed({
				refusal: { code: PROJECT_ACCOUNTS_NOT_ALLOWED_CODE },
			}),
		).toBe(true);
		expect(
			isProjectAccountsMoveWidens({ code: PROJECT_ACCOUNTS_MOVE_WIDENS_CODE }),
		).toBe(true);
		expect(isProjectAccountsNoKey({ code: PROJECT_ACCOUNTS_NO_KEY_CODE })).toBe(
			true,
		);
		expect(
			projectAccountsGoesByOtherApp({
				code: PROJECT_ACCOUNTS_OTHER_APP_CODE,
			}),
		).toBe(true);
		expect(
			projectAccountsGoesByOtherApp({
				refusal: { code: PROJECT_ACCOUNTS_OTHER_APP_CODE },
			}),
		).toBe(true);
	});
});
