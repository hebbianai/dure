import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	createStandalone: vi.fn(),
	existingFolders: new Set<string>(),
}));

vi.mock("@/lib/ipc", () => ({
	hmux: { createStandalone: mocks.createStandalone },
	homeDir: async () => "/home/person",
	inspectLocalDirectory: async (path: string) => {
		if (!mocks.existingFolders.has(path)) throw new Error("not a folder");
		return path;
	},
}));

import {
	restoreStandaloneShell,
	type StandaloneShellPane,
} from "@/lib/hmux/standalone/standaloneShellRestore";
import { hmuxStandaloneBinding } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";

const gone = hmuxStandaloneBinding("standalone_gone", "workspace-1");

function fresh(sessionId: string) {
	return {
		sessionId,
		workspaceId: "workspace-1",
		sessionClass: "standalone",
		capabilities: [],
	};
}

function pane(params: Record<string, unknown>) {
	let current = params;
	const persisted: Record<string, unknown>[] = [];
	const handle: StandaloneShellPane = {
		readParameters: () => current,
		persistParameters: (next) => {
			current = next;
			persisted.push(next);
		},
	};
	return {
		handle,
		persisted,
		replace: (next: Record<string, unknown>) => {
			current = next;
		},
	};
}

beforeEach(() => {
	mocks.createStandalone.mockReset();
	mocks.existingFolders.clear();
	useStore.setState({ sessionCwd: {}, hmuxSessionMetadata: {} });
});

describe("restoring a standalone shell whose Host is gone", () => {
	it("opens a fresh shell in the folder it was in, which goes on with the pane", async () => {
		mocks.existingFolders.add("/repo/packages/app");
		mocks.createStandalone.mockResolvedValue(fresh("standalone_fresh"));
		const shown = pane({
			sessionId: gone.sessionId,
			binding: gone,
			cwd: "/repo/packages/app",
			launchCwd: "/repo",
		});

		await expect(restoreStandaloneShell(shown.handle, gone)).resolves.toBe(
			"restored",
		);

		const [request] = mocks.createStandalone.mock.calls[0];
		expect(request).toMatchObject({ cwd: "/repo/packages/app" });
		expect(request).not.toHaveProperty("commandLine");
		expect(request.operationId).toMatch(/^restore_shell_[0-9a-f]{32}$/);
		expect(shown.persisted).toEqual([
			{
				sessionId: "standalone_fresh",
				binding: hmuxStandaloneBinding("standalone_fresh", "workspace-1"),
				cwd: "/repo/packages/app",
				bindingLineage: {
					through: {
						sessionId: "standalone_fresh",
						workspaceId: "workspace-1",
					},
					sessions: [
						{ sessionId: gone.sessionId, workspaceId: gone.workspaceId },
					],
				},
			},
		]);
	});

	it("asks Hmux for the same shell whoever restores it, and a new one only for another folder", async () => {
		mocks.existingFolders.add("/repo");
		mocks.existingFolders.add("/other");
		mocks.createStandalone.mockResolvedValue(fresh("standalone_fresh"));
		const params = { sessionId: gone.sessionId, binding: gone, cwd: "/repo" };

		await restoreStandaloneShell(pane(params).handle, gone);
		await restoreStandaloneShell(pane(params).handle, gone);
		await restoreStandaloneShell(
			pane({ ...params, cwd: "/other" }).handle,
			gone,
		);

		const ids = mocks.createStandalone.mock.calls.map(
			([request]) => request.operationId,
		);
		expect(ids[0]).toBe(ids[1]);
		expect(ids[2]).not.toBe(ids[0]);
	});

	it("opens in the nearest folder left when its own is gone", async () => {
		mocks.existingFolders.add("/repo");
		mocks.createStandalone.mockResolvedValue(fresh("standalone_fresh"));
		const shown = pane({
			sessionId: gone.sessionId,
			binding: gone,
			cwd: "/repo/.worktrees/removed",
		});

		await restoreStandaloneShell(shown.handle, gone);

		expect(mocks.createStandalone.mock.calls[0][0].cwd).toBe("/repo");
		expect(shown.persisted[0]).toMatchObject({ cwd: "/repo" });
	});

	it("leaves a pane that no longer shows the gone shell", async () => {
		const other = hmuxStandaloneBinding("standalone_other", "workspace-1");

		await expect(
			restoreStandaloneShell(
				pane({ sessionId: other.sessionId, binding: other, cwd: "/repo" })
					.handle,
				gone,
			),
		).resolves.toBe("settled");

		expect(mocks.createStandalone).not.toHaveBeenCalled();
	});

	it("keeps the shell another window already put in the pane", async () => {
		mocks.existingFolders.add("/repo");
		const shown = pane({
			sessionId: gone.sessionId,
			binding: gone,
			cwd: "/repo",
		});
		const created = fresh("standalone_fresh");
		mocks.createStandalone.mockImplementation(async () => {
			shown.replace({
				sessionId: created.sessionId,
				binding: hmuxStandaloneBinding(created.sessionId, created.workspaceId),
				cwd: "/repo",
			});
			return created;
		});

		await expect(restoreStandaloneShell(shown.handle, gone)).resolves.toBe(
			"restored",
		);
		expect(shown.persisted).toEqual([]);
	});

	it("does not take over a pane that moved on while the shell was created", async () => {
		mocks.existingFolders.add("/repo");
		const shown = pane({
			sessionId: gone.sessionId,
			binding: gone,
			cwd: "/repo",
		});
		const elsewhere = hmuxStandaloneBinding(
			"standalone_elsewhere",
			"workspace-1",
		);
		mocks.createStandalone.mockImplementation(async () => {
			shown.replace({
				sessionId: elsewhere.sessionId,
				binding: elsewhere,
				cwd: "/repo",
			});
			return fresh("standalone_fresh");
		});

		await expect(restoreStandaloneShell(shown.handle, gone)).resolves.toBe(
			"settled",
		);
		expect(shown.persisted).toEqual([]);
	});
});
