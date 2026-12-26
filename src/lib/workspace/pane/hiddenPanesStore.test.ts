// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	markPaneHidden,
	normalizeHiddenPaneAnchor,
	normalizeHiddenPanes,
	useHiddenPanes,
} from "@/lib/workspace/pane/hiddenPanesStore";

const KEY = "agent-ide-hidden-panes";
/** What another window hid. */
const theirs = { paneId: "pane-b", desktopId: "desk-2", at: 5 };
const stored = (): Record<string, unknown> =>
	JSON.parse(localStorage.getItem(KEY) ?? "null")?.state?.hidden ?? {};
const here = () => useHiddenPanes.getState().hidden;
/** Another window's write. This window hears of it only when told. */
function otherWindowWrites(hidden: Record<string, unknown>, heard = true) {
	localStorage.setItem(KEY, JSON.stringify({ state: { hidden }, version: 1 }));
	if (heard) window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
}

describe("hidden agent panes in several running windows", () => {
	beforeEach(async () => {
		localStorage.clear();
		useHiddenPanes.setState({ hidden: {} });
		await useHiddenPanes.persist.rehydrate();
	});

	it("shows a pane another window hid, and drops one it brought back, without a reload", async () => {
		otherWindowWrites({ "agent-b": theirs });
		await vi.waitFor(() => expect(here()).toEqual({ "agent-b": theirs }));
		otherWindowWrites({});
		await vi.waitFor(() => expect(here()).toEqual({}));
	});

	it("keeps a pane another window hid when this one hides a pane before it heard", async () => {
		otherWindowWrites({ "agent-b": theirs }, false);
		markPaneHidden("agent-a", "desk-1", "pane-a");
		await expect.poll(() => Object.keys(stored()).sort()).toEqual(["agent-a", "agent-b"]);
	});
});

describe("normalizeHiddenPanes", () => {
	it("손상 저장분을 조용히 버린다", () => {
		expect(
			normalizeHiddenPanes({
				ok: { desktopId: "desk-1", at: 5 },
				noDesktop: { at: 5 },
				badAt: { desktopId: "desk-1", at: "x" },
				junk: null,
			}),
		).toEqual({ ok: { desktopId: "desk-1", paneId: "agent:ok", at: 5 } });
		expect(normalizeHiddenPanes(null)).toEqual({});
		expect(normalizeHiddenPanes([1, 2])).toEqual({});
	});
});

describe("normalizeHiddenPaneAnchor", () => {
	it("이웃/floating 두 변형을 받고 손상분은 버린다", () => {
		expect(
			normalizeHiddenPaneAnchor({ referencePanelId: "p", direction: "left" }),
		).toEqual({ referencePanelId: "p", direction: "left" });
		expect(
			normalizeHiddenPaneAnchor({
				floating: { x: 1, y: 2, width: 300, height: 200 },
			}),
		).toEqual({ floating: { x: 1, y: 2, width: 300, height: 200 } });
		expect(
			normalizeHiddenPaneAnchor({ floating: { x: 1, y: 2, width: "w" } }),
		).toBeUndefined();
		expect(
			normalizeHiddenPaneAnchor({ referencePanelId: "p", direction: "sideways" }),
		).toBeUndefined();
		expect(normalizeHiddenPaneAnchor("junk")).toBeUndefined();
	});
});
