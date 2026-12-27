// @vitest-environment jsdom

// The rail over the real permission store: native permission events show and
// hide a plugin's view without a reload (moved from the store's own tests,
// which may not render a component).
import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ActivityRail } from "@/components/sidebar/ActivityRail";
import type { DurePluginPermissionSnapshot } from "@/lib/ipc/plugins";
import type { DurePluginViewContainer } from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import { resetPluginPermissionWorkspaceResourcesForTests } from "@/lib/plugins/usePluginPermissionWorkspace";
import { useStore } from "@/store";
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

function permission(recordRevision: string): DurePluginPermissionSnapshot {
	return pluginPermissionSnapshotFixture(input.pluginId, recordRevision);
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

describe("ActivityRail plugin permission", () => {
	it("updates contributed rail buttons from native permission events without a reload", async () => {
		const initialFocus = useStore.getState().focusCtx;
		const initialUiPrefs = useStore.getState().uiPrefs;
		const contribution = {
			plugin: { manifest: { id: input.pluginId } },
			contributionId: "dure.beads.views",
			container: { id: "issues", title: { default: "Beads" }, icon: "list_todo" },
		} as DurePluginViewContainer;
		useStore.setState({
			focusCtx: { cwd: input.workspaceRoot, source: "local", label: "repo" },
			uiPrefs: {
				...initialUiPrefs,
				railViews: { [pluginSidebarContainerKey(contribution)]: "shown" },
			},
		});
		mocks.get.mockResolvedValue({ ...permission("1"), enabled: false });
		const view = render(<ActivityRail onOpenSettings={vi.fn()} pluginContainers={[contribution]} />);
		try {
			await waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(1));
			expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
			act(() => mocks.listeners[0](permission("2")));
			expect(await screen.findByRole("button", { name: "Beads" })).toBeTruthy();
			act(() => mocks.listeners[0]({ ...permission("3"), enabled: false }));
			expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
			expect(mocks.get).toHaveBeenCalledTimes(1);
		} finally {
			view.unmount();
			useStore.setState({ focusCtx: initialFocus, uiPrefs: initialUiPrefs });
		}
	});

});
