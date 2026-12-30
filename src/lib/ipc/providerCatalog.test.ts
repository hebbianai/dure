import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { readProviderCatalog } from "./providerCatalog";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => vi.clearAllMocks());

describe("provider catalog transport", () => {
	it("uses only the requested generation for a work level catalog", async () => {
		const authority = testDureBackendRouteAuthority("backend-1", "generation-1", "server");
		const request = { providerId: "codex", authority };
		const answer = {
			schemaVersion: 1,
			backendId: "backend-1",
			backendGeneration: "generation-1",
			routeAuthority: authority,
			result: { schemaVersion: 1, models: [], workLevels: { state: "unavailable", reason: "unconfirmed" } },
		};
		vi.mocked(invoke).mockResolvedValueOnce(answer).mockResolvedValueOnce({
			...answer,
			backendGeneration: "generation-2",
			routeAuthority: testDureBackendRouteAuthority("backend-1", "generation-2", "server"),
		});
		expect((await readProviderCatalog(request)).workLevels).toEqual(answer.result.workLevels);
		expect(invoke).toHaveBeenCalledWith("dure_backend_request", expect.objectContaining({
			route: { kind: "exact", authority },
		}));
		await expect(readProviderCatalog(request)).rejects.toMatchObject({ code: "provider_catalog_backend_changed" });
		expect(invoke).toHaveBeenCalledTimes(2);
	});
	it("accepts newly reported models on the selected backend route", async () => {
		vi.mocked(invoke).mockResolvedValue({
			schemaVersion: 1,
			backendId: "backend-1",
			backendGeneration: "generation-1",
			routeAuthority: testDureBackendRouteAuthority(
				"backend-1",
				"generation-1",
			),
			result: {
				schemaVersion: 1,
				models: [
					{
						value: "next[1m]",
						displayName: "Next",
						supportsEffort: true,
						supportedEffortLevels: ["deep"],
					},
				],
			},
		});
		const { models } = await readProviderCatalog({
			providerId: "codex",
			profileId: "selected",
		});
		expect(models[0]).toMatchObject({
			value: "next[1m]",
			supportedEffortLevels: ["deep"],
		});
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "provider_catalog.read",
				route: { kind: "selected", profileId: "selected" },
				body: {
					schemaVersion: 1,
					providerId: "codex",
					credentialProfile: null,
				},
			}),
		);
	});
	it("carries the Chat runtime's version and each model's exact minimum", async () => {
		vi.mocked(invoke).mockResolvedValue({
			schemaVersion: 1,
			backendId: "backend-1",
			backendGeneration: "generation-1",
			routeAuthority: testDureBackendRouteAuthority(
				"backend-1",
				"generation-1",
			),
			result: {
				schemaVersion: 1,
				chatRuntimeVersion: "2.1.234",
				models: [
					{ value: "fable", minimumRuntimeVersion: "2.1.290" },
					{ value: "opus", minimumRuntimeVersion: "2.1" },
				],
			},
		});
		const catalog = await readProviderCatalog({
			providerId: "claude",
			profileId: "selected",
		});
		expect(catalog.chatRuntimeVersion).toBe("2.1.234");
		expect(catalog.models.map((model) => model.minimumRuntimeVersion)).toEqual([
			"2.1.290",
			undefined,
		]);
	});
	it("treats a missing or malformed Chat runtime version as unknown", async () => {
		for (const chatRuntimeVersion of [undefined, "latest", 2]) {
			vi.mocked(invoke).mockResolvedValue({
				schemaVersion: 1,
				backendId: "backend-1",
				backendGeneration: "generation-1",
				routeAuthority: testDureBackendRouteAuthority(
					"backend-1",
					"generation-1",
				),
				result: { schemaVersion: 1, chatRuntimeVersion, models: [] },
			});
			const catalog = await readProviderCatalog({
				providerId: "claude",
				profileId: "selected",
			});
			expect(catalog).toEqual({ models: [] });
		}
	});
	it("propagates discovery failures instead of substituting a curated list", async () => {
		vi.mocked(invoke).mockRejectedValue(new Error("offline"));
		await expect(
			readProviderCatalog({ providerId: "codex", profileId: "local" }),
		).rejects.toThrow();
	});
});
