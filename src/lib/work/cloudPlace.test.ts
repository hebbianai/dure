import { expect, it, vi } from "vitest";
import * as backend from "@/lib/ipc/dureBackend";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	cloudProblem,
	cloudProvider,
	cloudWriter,
	recentCloudEnvironments,
} from "./cloudPlace";

it("keeps the remote writer hidden while existing remote runs remain readable", () => {
	expect(cloudWriter("antigravity")).toBeUndefined();
	expect(cloudProvider("antigravity")).toBeDefined();
	const adapter = cloudWriter("antigravity", [
		"agent_spawn.cloud_antigravity.v1",
	]);
	expect(adapter?.requiresProject).toBe(true);
	expect(adapter?.environments).toBeUndefined();
	expect(adapter?.validId("project_A")).toBe(true);
	expect(adapter?.validId(" Project A ")).toBe(false);
	expect(cloudProvider("codex")?.validId("project_A")).toBe(false);
	const place = { kind: "cloud", environmentId: "project_A" } as const;
	expect(
		cloudProblem("antigravity", place, 0, true, "account"),
	).toBeUndefined();
	expect(cloudProblem("antigravity", place, 0, false, "account")).toBeTruthy();
	expect(cloudProblem("antigravity", place, 0, true, null)).toBeTruthy();
	expect(
		cloudProblem("antigravity", { kind: "cloud" }, 0, true, "account"),
	).toBeTruthy();
});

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
