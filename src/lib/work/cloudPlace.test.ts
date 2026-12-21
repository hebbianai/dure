import { expect, it, vi } from "vitest";
import * as backend from "@/lib/ipc/dureBackend";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { recentCloudEnvironments } from "./cloudPlace";

it("requests the selected login's environment history only on this computer", async () => {
	const entry = { id: "ws~asenvcfg_qa", project: "sample", at: 123 };
	const invokeCommand = vi.fn<backend.DureBackendInvoke>().mockResolvedValue({
		schemaVersion: 1,
		backendId: "backend-local",
		backendGeneration: "gen-1",
		routeAuthority: testDureBackendRouteAuthority("backend-local", "gen-1"),
		result: { schemaVersion: 1, environments: [entry] },
	});
	const create = backend.createDureBackendRequester;
	vi.spyOn(backend, "createDureBackendRequester").mockImplementationOnce(
		(options) => create({ ...options, invokeCommand }),
	);
	expect(
		await recentCloudEnvironments("codex", "work", "generation-2"),
	).toEqual([entry]);
	expect(invokeCommand).toHaveBeenCalledExactlyOnceWith(
		"dure_backend_request",
		{
			route: { kind: "selected", profileId: "local" },
			operation: "agent_spawn.cloud_environments",
			body: {
				schemaVersion: 1,
				providerId: "codex",
				referenceId: "work",
				credentialGeneration: "generation-2",
			},
		},
	);
});
