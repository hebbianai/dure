import { invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { recentCloudEnvironments } from "./cloudPlace";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("requests the selected login's environment history only on this computer", async () => {
	const entry = { id: "ws~asenvcfg_qa", project: "sample", at: 123 };
	vi.mocked(invoke).mockResolvedValueOnce({
		schemaVersion: 1,
		backendId: "backend-local",
		backendGeneration: "gen-1",
		routeAuthority: testDureBackendRouteAuthority("backend-local", "gen-1"),
		result: { schemaVersion: 1, environments: [entry] },
	});
	expect(
		await recentCloudEnvironments("codex", "work", "generation-2"),
	).toEqual([entry]);
	expect(invoke).toHaveBeenCalledExactlyOnceWith("dure_backend_request", {
		route: { kind: "selected", profileId: "local" },
		operation: "agent_spawn.cloud_environments",
		body: {
			schemaVersion: 1,
			providerId: "codex",
			referenceId: "work",
			credentialGeneration: "generation-2",
		},
	});
});
