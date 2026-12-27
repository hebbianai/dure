// @vitest-environment jsdom
import {
	createDockview,
	type DockviewApi,
	type SerializedDockview,
} from "dockview-react";
import { afterEach, expect, it, vi } from "vitest";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";
import {
	openMobileSimulatorPanelInSpace,
	openMobileSimulatorPanelOnDesktop,
} from "./openMobileSimulatorPanel";

const holder = vi.hoisted(() => ({
	api: undefined as DockviewApi | undefined,
	desktopId: "",
	publishLayoutPush: vi.fn(),
}));
vi.mock("@/lib/workspace/layout/layoutPushChannel", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/workspace/layout/layoutPushChannel")
	>()),
	publishLayoutPush: holder.publishLayoutPush,
}));
vi.mock("@/lib/workspace/dock", () => ({
	withDesktopDockview: (id: string, open: (api: DockviewApi) => void) => {
		holder.desktopId = id;
		if (holder.api) open(holder.api);
	},
}));
afterEach(() => {
	if (holder.api) unregisterDockview("space-one", holder.api);
	holder.api?.dispose();
	holder.api = undefined;
	holder.publishLayoutPush.mockClear();
});
function mountedSpace(): DockviewApi {
	const element = document.createElement("div");
	const api = createDockview(element, {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	api.layout(1000, 700);
	holder.api = api;
	registerDockview("space-one", api);
	useStore.setState({
		spaces: [
			{ id: "space-one", name: "One" },
			{ id: "space-two", name: "Two" },
		],
		activeSpaceId: "space-two",
		layouts: {},
	});
	return api;
}
it("opens in the requested Space and focuses the same pane without replacing its selected device", () => {
	const element = document.createElement("div");
	holder.api = createDockview(element, {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	openMobileSimulatorPanelOnDesktop("space-one");
	expect(holder.desktopId).toBe("space-one");
	const panel = holder.api.panels[0];
	expect(panel.api.component).toBe("mobileSimulator");
	const device = { platform: "ios", id: "exact-device" };
	panel.api.updateParameters({ device });
	openMobileSimulatorPanelOnDesktop("space-one");
	expect(holder.api.panels).toHaveLength(1);
	expect(panel.params?.device).toEqual(device);
});

// Only a window that has the keyboard saves its layout by itself, and a
// request can come while another window has it.
it("saves the Space's layout with the simulator a request opened there", async () => {
	const api = mountedSpace();
	const opened = await openMobileSimulatorPanelInSpace("space-one");
	expect(opened).toEqual({
		panelId: api.panels[0].id,
		component: "mobileSimulator",
		reused: false,
	});
	expect(useStore.getState().activeSpaceId).toBe("space-one");
	const saved = useStore.getState().layouts["space-one"] as SerializedDockview;
	expect(Object.keys(saved.panels)).toEqual([opened.panelId]);
	// Another window that holds the Space is told to take the saved layout.
	expect(holder.publishLayoutPush.mock.calls).toEqual([[["space-one"]]]);
	expect(await openMobileSimulatorPanelInSpace("space-one")).toEqual({
		...opened,
		reused: true,
	});
	expect(api.panels).toHaveLength(1);
});

it("refuses a Space that was replaced while the simulator opened, and leaves no pane", async () => {
	const api = mountedSpace();
	const replaced = api.onDidAddPanel(() =>
		unregisterDockview("space-one", api),
	);
	await expect(
		openMobileSimulatorPanelInSpace("space-one"),
	).rejects.toMatchObject({
		code: "pane_changed",
		message: "Space space-one changed before the simulator pane was saved",
	});
	replaced.dispose();
	expect(api.panels).toEqual([]);
	expect(useStore.getState().layouts).toEqual({});
	expect(holder.publishLayoutPush).not.toHaveBeenCalled();
});

it("opens no simulator for a request that names a Space that is gone", async () => {
	const api = mountedSpace();
	await expect(openMobileSimulatorPanelInSpace("gone")).rejects.toThrow(
		"Space gone does not exist",
	);
	expect(api.panels).toEqual([]);
	expect(useStore.getState().activeSpaceId).toBe("space-two");
	expect(useStore.getState().layouts).toEqual({});
	expect(holder.publishLayoutPush).not.toHaveBeenCalled();
});
