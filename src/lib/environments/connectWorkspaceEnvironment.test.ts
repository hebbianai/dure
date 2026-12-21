import { beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkspaceEnvironment } from "@/lib/environments/workspaceEnvironmentContract";

const mocks = vi.hoisted(() => ({
	createSshHostDurably: vi.fn(),
	ensureProjectForPath: vi.fn(),
}));

vi.mock("@/lib/ssh/sshCredentialLifecycle", () => ({
	createSshHostDurably: mocks.createSshHostDurably,
}));

vi.mock("@/store", () => ({
	useStore: {
		getState: () => ({
			ensureProjectForPath: mocks.ensureProjectForPath,
		}),
	},
}));

import {
	connectWorkspaceEnvironment,
	WorkspaceEnvironmentConnectError,
} from "./connectWorkspaceEnvironment";

const ENVIRONMENT: WorkspaceEnvironment = {
	id: `env-${"a".repeat(64)}`,
	revision: 1,
	name: "vm-two",
	projectPath: "/repo",
	recipeId: "vm",
	recipeName: "VM",
	status: "running",
	error: null,
	createdAtMs: 1,
	updatedAtMs: 2,
	canSuspend: false,
	connection: {
		host: "127.0.0.1",
		port: 2222,
		user: "dev",
		keyPath: null,
		projectRoot: "/srv/app",
	},
};

beforeEach(() => {
	vi.clearAllMocks();
});

describe("connectWorkspaceEnvironment", () => {
	it("attaches the registered Host ID when opening the remote project fails", async () => {
		mocks.createSshHostDurably.mockResolvedValue({
			host: { id: "host-vm-2", name: "vm-two" },
		});
		const refusal =
			"remote_hmux_host_untrusted: [127.0.0.1]:2222 has no enrolled known_hosts key";
		mocks.ensureProjectForPath.mockRejectedValue(new Error(refusal));

		const caught = await connectWorkspaceEnvironment(ENVIRONMENT).catch(
			(error: unknown) => error,
		);

		expect(caught).toBeInstanceOf(WorkspaceEnvironmentConnectError);
		expect((caught as WorkspaceEnvironmentConnectError).hostId).toBe(
			"host-vm-2",
		);
		expect((caught as WorkspaceEnvironmentConnectError).message).toBe(refusal);
	});
});
