import { expect, it, vi } from "vitest";
import { currentLang, setLang } from "@/lib/i18n";
import * as backend from "@/lib/ipc/dureBackend";
import { cloudTurnFailures } from "@/qa/cloudTurnFailures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	checkCloudTask,
	chooseCloudPlace,
	cloudProblem,
	cloudProvider,
	cloudWriter,
	readCloudEnvironments,
} from "./cloudPlace";

it.each(cloudTurnFailures)("uses the same Codex Cloud guidance for $code at launch", ({ code, words }) => {
	const language = currentLang();
	setLang("en");
	try {
		expect(cloudProvider("codex")?.failure(code)).toBe(
			code === "cloud_turn_failed" ? undefined : words,
		);
	} finally {
		setLang(language);
	}
});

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

it("requests the selected login and folder only on this computer", async () => {
	const entry = { id: "ws~asenvcfg_qa", project: "sample", at: 123 };
	const catalog = [{ id: entry.id, name: "Build", shared: false }];
	const invokeCommand = vi.fn<backend.DureBackendInvoke>().mockResolvedValue({
		schemaVersion: 1,
		backendId: "backend-local",
		backendGeneration: "gen-1",
		routeAuthority: testDureBackendRouteAuthority("backend-local", "gen-1"),
		result: {
			schemaVersion: 1,
			environments: [entry],
			catalog,
			lastUsed: entry.id,
		},
	});
	const create = backend.createDureBackendRequester;
	vi.spyOn(backend, "createDureBackendRequester").mockImplementationOnce(
		(options) => create({ ...options, invokeCommand }),
	);
	expect(
		await readCloudEnvironments("codex", "work", "generation-2", "/repo"),
	).toEqual({ recent: [entry], catalog, lastUsed: entry.id });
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
				place: { kind: "folder", path: "/repo" },
			},
		},
	);
});

it("falls back to recent runs when the backend only accepts the previous read", async () => {
	const entry = { id: "ws~asenvcfg_qa", project: "sample", at: 123 };
	const request = vi
		.fn()
		.mockRejectedValueOnce(
			new backend.DureBackendRequestError(
				"backend_transport_capability_missing",
				"Older backend",
				{ kind: "transport" },
				{ capability: "agent_spawn.cloud_environments.v1" },
			),
		)
		.mockResolvedValueOnce({
			result: { schemaVersion: 1, environments: [entry] },
		});
	vi.spyOn(backend, "createDureBackendRequester").mockReturnValueOnce(request);
	const choices = await readCloudEnvironments("codex", "work", "generation-2");
	expect(choices.recent).toEqual([entry]);
	expect(choices.catalog).toBeUndefined();
	expect(request.mock.calls[1][1]).not.toHaveProperty("place");
});

it("stops a start in the cloud only for what the task has", async () => {
	const failed = (code: string) =>
		new backend.DureBackendRequestError(code, code, { kind: "operation", disposition: "terminal" });
	const request = vi.fn();
	const create = vi.spyOn(backend, "createDureBackendRequester").mockReturnValue(request);
	try {
		const body = { note: "Look at the cache", onlyIfChosen: true };
		request.mockRejectedValueOnce(failed("cloud_task_private"));
		await expect(checkCloudTask(body)).rejects.toThrow("cloud_task_private");
		expect(request).toHaveBeenCalledWith("agent_spawn.choose_place", { ...body, checkOnly: true, onlyIfChosen: false });
		for (const cause of [failed("backend_capability_required"), new Error("Response lost")]) {
			request.mockRejectedValueOnce(cause);
			await expect(checkCloudTask(body)).resolves.toBeUndefined();
		}
	} finally {
		create.mockRestore();
	}
});

it("still asks for a place without text on a backend that predates the check", async () => {
	const request = vi.fn().mockRejectedValueOnce(new backend.DureBackendRequestError(
		"backend_transport_capability_missing", "Older backend", { kind: "transport" },
		{ capability: "agent_spawn.cloud_task_private.v1" },
	)).mockResolvedValueOnce({ result: { schemaVersion: 1, destination: { kind: "cloud" } } });
	const create = vi.spyOn(backend, "createDureBackendRequester").mockReturnValue(request);
	try {
		await expect(chooseCloudPlace({ schemaVersion: 1, note: "Task" })).resolves.toEqual({ kind: "cloud" });
		expect(request.mock.calls[1][1]).toEqual({ schemaVersion: 1 });
	} finally {
		create.mockRestore();
	}
});
