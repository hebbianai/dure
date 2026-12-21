// @vitest-environment jsdom

import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	publishPluginPermissionSnapshot,
	refreshPluginPermissionWorkspace,
	resetPluginPermissionWorkspaceResourcesForTests,
	usePluginPermissionWorkspace,
	usePluginsEnabled,
} from "@/lib/plugins/usePluginPermissionWorkspace";
import type { DurePluginPermissionSnapshot } from "@/lib/ipc/plugins";
import { pluginPermissionSnapshotFixture } from "@/test/pluginPermissionFixtures";

const mocks = vi.hoisted(() => ({
	get: vi.fn(),
	listen: vi.fn(),
	listeners: [] as Array<(snapshot: DurePluginPermissionSnapshot) => void>,
}));

vi.mock("@/lib/ipc", async (importOriginal) => ({
	...await importOriginal<typeof import("@/lib/ipc")>(),
	durePluginPermissionGet: mocks.get,
	onDurePluginPermissionEvent: mocks.listen,
}));

const input = { pluginId: "dure.beads", workspaceRoot: "/work/repo" };

function permission(
	recordRevision: string,
	decision: DurePluginPermissionSnapshot["decision"] = "approve",
	workspaceIdentity = `sha256:${"b".repeat(64)}`,
): DurePluginPermissionSnapshot {
	return pluginPermissionSnapshotFixture(
		input.pluginId,
		recordRevision,
		decision,
		workspaceIdentity,
	);
}

beforeEach(() => {
	mocks.listen.mockImplementation(
		async (callback: (snapshot: DurePluginPermissionSnapshot) => void) => {
			mocks.listeners.push(callback);
			return vi.fn();
		},
	);
});

afterEach(() => {
	resetPluginPermissionWorkspaceResourcesForTests();
	mocks.get.mockReset();
	mocks.listen.mockReset();
	mocks.listeners.length = 0;
});

describe("usePluginsEnabled (#2847)", () => {
	it("tells which of several plugins are on for one workspace, and none without one", async () => {
		const off = { ...permission("1"), enabled: false };
		const other = {
			...off,
			plan: { ...off.plan, identity: { ...off.plan.identity, plugin_id: "dure.other" } },
		};
		mocks.get.mockImplementation(async ({ plugin_id }: { plugin_id: string }) =>
			plugin_id === "dure.other" ? other : permission("1"),
		);
		const { result, rerender } = renderHook(
			({ root }: { root: string | null }) =>
				usePluginsEnabled(["dure.other", input.pluginId], root),
			{ initialProps: { root: input.workspaceRoot as string | null } },
		);
		await waitFor(() => expect([...result.current]).toEqual([input.pluginId]));
		expect(mocks.get).toHaveBeenCalledTimes(2);
		rerender({ root: null });
		expect(result.current.size).toBe(0);
	});

	it("counts a plugin whose plan changed since its review as off", async () => {
		mocks.get.mockResolvedValue({
			...permission("1"),
			plan_comparison: "changed_since_review",
		});
		const { result } = renderHook(() =>
			usePluginsEnabled([input.pluginId], input.workspaceRoot),
		);
		await waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(1));
		await act(async () => {});
		expect(result.current.size).toBe(0);
		act(() => mocks.listeners[0](permission("2")));
		await waitFor(() => expect([...result.current]).toEqual([input.pluginId]));
	});
});

describe("usePluginPermissionWorkspace", () => {
	it("keeps a newer native event above delayed get and mutation responses", async () => {
		let resolveGet!: (snapshot: DurePluginPermissionSnapshot) => void;
		mocks.get.mockReturnValue(
			new Promise<DurePluginPermissionSnapshot>((resolve) => {
				resolveGet = resolve;
			}),
		);
		const first = renderHook(() => usePluginPermissionWorkspace(input));
		const second = renderHook(() => usePluginPermissionWorkspace(input));
		await waitFor(() => expect(mocks.listeners).toHaveLength(1));

		act(() => mocks.listeners[0](permission("2")));
		await act(async () => resolveGet(permission("1")));

		await waitFor(() =>
			expect(first.result.current.permission?.record_revision).toBe("2"),
		);
		act(() => {
			mocks.listeners[0](permission("1"));
			publishPluginPermissionSnapshot(permission("1"));
		});
		expect(first.result.current.permission?.record_revision).toBe("2");
		expect(second.result.current).toEqual(first.result.current);
		expect(mocks.get).toHaveBeenCalledTimes(1);
	});

	it("fails every shared consumer closed on an equal-revision conflict", async () => {
		mocks.get.mockResolvedValueOnce(permission("2"));
		const first = renderHook(() => usePluginPermissionWorkspace(input));
		const second = renderHook(() => usePluginPermissionWorkspace(input));
		await waitFor(() =>
			expect(first.result.current.permission?.record_revision).toBe("2"),
		);
		mocks.get.mockReturnValue(new Promise(() => {}));

		act(() => mocks.listeners[0](permission("2", "reject")));

		await waitFor(() => expect(first.result.current.permission).toBeNull());
		expect(first.result.current.permissionError).toBe(
			"plugin_permission_snapshot_conflict",
		);
		expect(second.result.current).toEqual(first.result.current);
		expect(mocks.listeners).toHaveLength(1);
	});

	it("retries native event registration on an explicit refresh", async () => {
		mocks.listen.mockRejectedValueOnce(new Error("listener unavailable"));
		mocks.get.mockResolvedValue(permission("1"));
		const view = renderHook(() => usePluginPermissionWorkspace(input));
		await waitFor(() => expect(view.result.current.permissionLoaded).toBe(true));
		expect(mocks.listen).toHaveBeenCalledTimes(1);
		expect(mocks.get).not.toHaveBeenCalled();
		expect(view.result.current.permission).toBeNull();
		expect(view.result.current.permissionError).toContain(
			"plugin_permission_event_subscription_failed",
		);

		act(() => publishPluginPermissionSnapshot(permission("1")));
		expect(view.result.current.permission).toBeNull();

		act(() => refreshPluginPermissionWorkspace(input));

		await waitFor(() => expect(mocks.listen).toHaveBeenCalledTimes(2));
		expect(mocks.listeners).toHaveLength(1);
		await waitFor(() =>
			expect(view.result.current.permission?.record_revision).toBe("1"),
		);
	});

	it("adopts a rotated workspace identity only from an authoritative refresh", async () => {
		const oldIdentity = `sha256:${"b".repeat(64)}`;
		const newIdentity = `sha256:${"e".repeat(64)}`;
		mocks.get.mockResolvedValueOnce(permission("1", "approve", oldIdentity));
		const view = renderHook(() => usePluginPermissionWorkspace(input));
		await waitFor(() =>
			expect(view.result.current.permission?.plan.workspace_identity).toBe(
				oldIdentity,
			),
		);

		act(() => mocks.listeners[0](permission("2", "approve", newIdentity)));
		expect(view.result.current.permission?.plan.workspace_identity).toBe(
			oldIdentity,
		);

		mocks.get.mockResolvedValueOnce(permission("1", "approve", newIdentity));
		act(() => refreshPluginPermissionWorkspace(input));
		await waitFor(() =>
			expect(view.result.current.permission?.plan.workspace_identity).toBe(
				newIdentity,
			),
		);
		act(() => mocks.listeners[0](permission("3", "approve", oldIdentity)));
		expect(view.result.current.permission?.plan.workspace_identity).toBe(
			newIdentity,
		);
});

	it("reloads every active resource after shared listener recovery without publishing to an unmounted peer", async () => {
		const secondInput = { ...input, workspaceRoot: "/work/other" };
		const getResolvers = new Map<
			string,
			(snapshot: DurePluginPermissionSnapshot) => void
		>();
		mocks.listen.mockRejectedValueOnce(new Error("listener unavailable"));
		mocks.get.mockImplementation(
			(request: { workspace_root: string }) =>
				new Promise<DurePluginPermissionSnapshot>((resolve) => {
					getResolvers.set(request.workspace_root, resolve);
				}),
		);

		const first = renderHook(() => usePluginPermissionWorkspace(input));
		const secondPermissions: Array<DurePluginPermissionSnapshot | null> = [];
		const second = renderHook(() => {
			const snapshot = usePluginPermissionWorkspace(secondInput);
			secondPermissions.push(snapshot.permission);
			return snapshot;
		});
		await waitFor(() =>
			expect(first.result.current.permissionError).toContain(
				"plugin_permission_event_subscription_failed",
			),
		);
		await waitFor(() =>
			expect(second.result.current.permissionError).toContain(
				"plugin_permission_event_subscription_failed",
			),
		);
		expect(mocks.listen).toHaveBeenCalledTimes(1);
		expect(mocks.get).not.toHaveBeenCalled();

		act(() => refreshPluginPermissionWorkspace(input));

		await waitFor(() => expect(mocks.listen).toHaveBeenCalledTimes(2));
		await waitFor(() => expect(getResolvers.size).toBe(2));
		expect(
			mocks.get.mock.calls
				.map(([request]) => request.workspace_root)
				.sort(),
		).toEqual([input.workspaceRoot, secondInput.workspaceRoot].sort());

		second.unmount();
		await act(async () => Promise.resolve());
		const secondRenderCount = secondPermissions.length;
		const secondPermission = permission("1");
		secondPermission.plan.workspace_identity = `sha256:${"e".repeat(64)}`;
		await act(async () => {
			getResolvers.get(input.workspaceRoot)?.(permission("1"));
			getResolvers.get(secondInput.workspaceRoot)?.(secondPermission);
		});

		await waitFor(() =>
			expect(first.result.current.permission?.record_revision).toBe("1"),
		);
		expect(secondPermissions).toHaveLength(secondRenderCount);
	});
});
