// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const current = vi.hoisted(() => ({ label: undefined as string | undefined }));
vi.mock("@/lib/platform/windowBroadcast", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/windowBroadcast")>()),
	currentWindowLabel: () => current.label,
}));

import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	onSpaceWindowRequest,
	type SpaceWindowRequest,
} from "@/lib/workspace/window/spaceWindow";
import { popoutWindowLabel } from "@/lib/workspace/window/windowLabel";
import { useStore } from "@/store";

describe("setActiveSpace intent", () => {
	beforeEach(() => {
		useStore.setState((state) => ({
			spaces: [
				{ id: "one", name: "One" },
				{ id: "two", name: "Two" },
			],
			activeSpaceId: "one",
			uiPrefs: { ...state.uiPrefs, tabOrder: "manual" },
		}));
		useWindowSidebarStore.getState().setTab("files");
		useWindowSidebarStore.getState().setTab("work");
	});

	afterEach(() => {
		useWindowSidebarStore.getState().setTab("spaces");
	});

	it("brings the Spaces deck forward on a reveal, back to the tab it was shown with", () => {
		useStore.getState().setActiveSpace("two", "reveal");
		expect(useStore.getState().activeSpaceId).toBe("two");
		expect(useWindowSidebarStore.getState().tab).toBe("files");
	});

	it("reveals the Space already active, without rewriting the store", () => {
		const before = useStore.getState();
		useStore.getState().setActiveSpace("one", "reveal");
		expect(useStore.getState()).toBe(before);
		expect(useWindowSidebarStore.getState().tab).toBe("files");
	});

	it("leaves the Work view in front on a mount", () => {
		useStore.getState().setActiveSpace("two", "mount");
		expect(useStore.getState().activeSpaceId).toBe("two");
		expect(useWindowSidebarStore.getState().tab).toBe("work");
	});

	it("still records a visit for recent tab order", () => {
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, tabOrder: "recent" },
			spaceVisits: {},
		}));
		useStore.getState().setActiveSpace("one", "reveal");
		expect(useStore.getState().spaceVisits.one).toBeTypeOf("number");
	});

	it("treats a new Space made active as a reveal, and an inactive one as nothing", () => {
		useStore.getState().addSpace({ activate: false });
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		const id = useStore.getState().addSpace();
		expect(useStore.getState().activeSpaceId).toBe(id);
		expect(useWindowSidebarStore.getState().tab).toBe("files");
	});
});

describe("a popout Space and the window that shows it", () => {
	const asked: SpaceWindowRequest[] = [];
	let stop = () => {};

	beforeEach(() => {
		useStore.setState((state) => ({
			spaces: [
				{ id: "one", name: "One" },
				{ id: "two", name: "Two" },
				{ id: "held", name: "chat-a", kind: "popout", originSpaceId: "one" },
			],
			activeSpaceId: "two",
			spaceVisits: {},
			uiPrefs: { ...state.uiPrefs, tabOrder: "manual" },
		}));
		useWindowSidebarStore.getState().setTab("work");
		current.label = "main";
		asked.length = 0;
		stop = onSpaceWindowRequest((request) => asked.push(request));
	});

	afterEach(() => {
		stop();
		current.label = undefined;
		useWindowSidebarStore.getState().setTab("spaces");
	});

	it.each(["manual", "recent"] as const)(
		"takes a person to its window instead of showing it in another, with %s tab order",
		(tabOrder) => {
			useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, tabOrder } }));
			useStore.getState().setActiveSpace("held", "reveal");
			expect(useStore.getState().activeSpaceId).toBe("two");
			expect(useStore.getState().spaceVisits).toEqual({});
			expect(useWindowSidebarStore.getState().tab).toBe("work");
			expect(asked).toEqual([{ spaceId: "held" }]);
		},
	);

	it("is not mounted by another window, and nobody is taken anywhere", () => {
		useStore.getState().setActiveSpace("held", "mount");
		expect(useStore.getState().activeSpaceId).toBe("two");
		expect(asked).toEqual([]);
	});

	it("is shown by its own window", () => {
		current.label = popoutWindowLabel("held");
		useStore.getState().setActiveSpace("held", "reveal");
		expect(useStore.getState().activeSpaceId).toBe("held");
		expect(asked).toEqual([]);
	});

	it("is shown where there is no window to tell apart", () => {
		current.label = undefined;
		useStore.getState().setActiveSpace("held", "reveal");
		expect(useStore.getState().activeSpaceId).toBe("held");
		expect(asked).toEqual([]);
	});

	it("is not what a window goes to when the Space it shows is removed", () => {
		useStore.getState().removeSpace("two");
		expect(useStore.getState().activeSpaceId).toBe("one");
	});

	it("leaves its own window on the last Space left when it is removed", () => {
		current.label = popoutWindowLabel("held");
		useStore.setState({ activeSpaceId: "held" });
		useStore.getState().removeSpace("held");
		expect(useStore.getState().activeSpaceId).toBe("two");
	});

	it("is never the only Space left: the main window gets one to show", () => {
		useStore.getState().removeSpace("two");
		useStore.getState().removeSpace("one");
		const { spaces, activeSpaceId } = useStore.getState();
		expect(spaces.map((space) => space.kind)).toEqual(["popout", undefined]);
		expect(spaces[1].name).toBe("Main");
		expect(activeSpaceId).toBe(spaces[1].id);
	});

	it("is not made active by another window that adds one", () => {
		const id = useStore.getState().addSpace({ kind: "popout", originSpaceId: "one" });
		expect(useStore.getState().spaces.map((space) => space.id)).toContain(id);
		expect(useStore.getState().activeSpaceId).toBe("two");
		expect(useWindowSidebarStore.getState().tab).toBe("work");
	});
});
