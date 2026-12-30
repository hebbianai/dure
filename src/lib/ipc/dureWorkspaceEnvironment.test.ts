import { invoke } from "@tauri-apps/api/core";
import { beforeEach, expect, it, vi } from "vitest";
import {
	listEnvironments,
	transitionEnvironment,
} from "@/lib/ipc/dureWorkspaceEnvironment";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	environmentActions,
	parseEnvironment,
	type WorkspaceEnvironment,
} from "@/lib/environments/workspaceEnvironmentContract";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => vi.resetAllMocks());
const environment: WorkspaceEnvironment = {
	id: `env-${"a".repeat(64)}`,
	revision: 2,
	name: "Task",
	projectPath: "/repo",
	recipeId: "lima",
	recipeName: "Lima",
	status: "running",
	error: null,
	createdAtMs: 1,
	updatedAtMs: 2,
	canSuspend: true,
	connection: {
		host: "127.0.0.1",
		port: 2222,
		user: "dure",
		keyPath: null,
		projectRoot: "/home/dure/project",
	},
};
const authority = testDureBackendRouteAuthority(
	"backend-1",
	"generation-1",
	"local",
);
function respond(result: unknown) {
	vi.mocked(invoke).mockResolvedValue({
		schemaVersion: 1,
		backendId: "backend-1",
		backendGeneration: "generation-1",
		routeAuthority: authority,
		result,
	});
}
it("cleanup remains available without resume and pending operations cannot be repeated", () => {
	expect(environmentActions(environment, false)).toEqual([
		"suspend",
		"destroy",
	]);
	expect(
		environmentActions({ ...environment, status: "suspended" }, false),
	).toEqual(["destroy"]);
	expect(
		environmentActions({ ...environment, status: "suspended" }, true),
	).toEqual(["resume", "destroy"]);
	expect(
		environmentActions({ ...environment, status: "destroying" }, true),
	).toEqual([]);
	expect(
		environmentActions(
			{ ...environment, status: "cleanup_failed", connection: null },
			false,
		),
	).toEqual(["destroy"]);
});
it("rejects incomplete running state and invalid connection values", () => {
	expect(parseEnvironment({ ...environment, connection: null })).toBeNull();
	expect(
		parseEnvironment({
			...environment,
			connection: { ...environment.connection, port: 0 },
		}),
	).toBeNull();
	expect(
		parseEnvironment({
			...environment,
			connection: { ...environment.connection, user: "bad user" },
		}),
	).toBeNull();
	expect(
		parseEnvironment({ ...environment, status: "creating", connection: null }),
	).not.toBeNull();
});
it("lists only on the explicit local route and rejects duplicate identities", async () => {
	respond({
		schemaVersion: 1,
		proAvailable: true,
		environments: [environment],
	});
	expect(await listEnvironments()).toMatchObject({ environments: [environment], resumeAvailable: true });
	expect(invoke).toHaveBeenCalledWith(
		"dure_backend_request",
		expect.objectContaining({
			route: { kind: "selected", profileId: "local" },
		}),
	);
	respond({
		schemaVersion: 1,
		proAvailable: true,
		environments: [environment, environment],
	});
	await expect(listEnvironments()).rejects.toMatchObject({
		code: "environment_response_invalid",
	});
});
it("lifecycle sends the observed revision and never retries transport failures", async () => {
	vi.mocked(invoke).mockRejectedValue(new Error("lost acknowledgement"));
	await expect(
		transitionEnvironment(environment, "destroy", authority),
	).rejects.toThrow();
	expect(invoke).toHaveBeenCalledOnce();
	expect(invoke).toHaveBeenCalledWith(
		"dure_backend_request",
		expect.objectContaining({
			body: expect.objectContaining({
				action: "transition",
				expectedRevision: 2,
				id: environment.id,
				operation: "destroy",
			}),
		}),
	);
});

it("keeps a Windows project path local to the backend", () => {
	const projectPath = "C:\\My Project";
	expect(parseEnvironment({ ...environment, projectPath })?.projectPath).toBe(projectPath);
	expect(parseEnvironment({ ...environment, projectPath: "C:relative" })).toBeNull();
	expect(
		parseEnvironment({
			...environment,
			connection: { ...environment.connection, projectRoot: projectPath },
		}),
	).toBeNull();
});
