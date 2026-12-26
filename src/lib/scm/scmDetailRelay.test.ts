// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	consumeFreshScmDetail,
	onScmDetail,
	openScmDetailInWindow,
} from "@/lib/scm/scmDetailRelay";
import { openSourceControlWindow } from "@/lib/workspace/window/windows";
import type { Project } from "@/types";

vi.mock("@/lib/workspace/window/windows", () => ({
	openSourceControlWindow: vi.fn(async () => {}),
}));

const KEY = "agent-ide-scm-detail";
const repo = { id: "p", name: "Repo", path: "/repo", kind: "local" } as Project;
const CLICKED_AT = Date.UTC(2026, 0, 1);

/** A window that is open: what it was told to show, and how to stop it. */
function openWindow() {
	const shown: unknown[] = [];
	return { shown, close: onScmDetail((request) => shown.push(request)) };
}

/** The browser tells the other windows what was written to storage. */
function tellWindows(newValue: string | null, key = KEY) {
	window.dispatchEvent(new StorageEvent("storage", { key, newValue }));
}

/** A click, and what it left in storage. */
function click(kind: "file" | "commit", ref: string) {
	openScmDetailInWindow(kind, repo, ref);
	return localStorage.getItem(KEY);
}

beforeEach(() => {
	localStorage.clear();
	vi.mocked(openSourceControlWindow).mockClear();
	vi.useFakeTimers({ now: CLICKED_AT });
});
afterEach(() => vi.useRealTimers());

describe("a row clicked in the sidebar's source control", () => {
	it("opens the window, which starts with the file that was clicked", () => {
		click("file", "src/a.ts");

		expect(openSourceControlWindow).toHaveBeenCalledTimes(1);
		expect(consumeFreshScmDetail()).toMatchObject({
			kind: "file",
			ref: "src/a.ts",
			project: { name: "Repo", path: "/repo", kind: "local" },
		});
	});

	it.each([
		["a second", 1_000],
		["most of a minute", 45_000],
		["four minutes", 4 * 60_000],
	])("starts the window with that file when it took %s to be ready", (_, readyAfterMs) => {
		click("file", "src/a.ts");
		vi.setSystemTime(CLICKED_AT + readyAfterMs);

		expect(consumeFreshScmDetail()).toMatchObject({ kind: "file", ref: "src/a.ts" });
	});

	it("starts the window with a commit clicked while it was still loading", () => {
		click("file", "src/a.ts");
		vi.setSystemTime(CLICKED_AT + 20_000);
		click("commit", "abc123");
		vi.setSystemTime(CLICKED_AT + 40_000);

		expect(consumeFreshScmDetail()).toMatchObject({ kind: "commit", ref: "abc123" });
	});

	it("is for one window: a window opened right afterwards starts without it", () => {
		click("file", "src/a.ts");
		expect(consumeFreshScmDetail()).not.toBeNull();

		vi.setSystemTime(CLICKED_AT + 2_000);
		expect(consumeFreshScmDetail()).toBeNull();
	});

	it("is dropped when no window took it for minutes", () => {
		click("file", "src/a.ts");
		vi.setSystemTime(CLICKED_AT + 6 * 60_000);

		expect(consumeFreshScmDetail()).toBeNull();
		expect(localStorage.getItem(KEY)).toBeNull();
	});
});

describe("a row clicked while the source control window is open", () => {
	it("shows in that window, and a window opened afterwards starts without it", () => {
		const open = openWindow();

		tellWindows(click("commit", "abc123"));
		open.close();

		expect(open.shown).toEqual([
			expect.objectContaining({ kind: "commit", ref: "abc123" }),
		]);
		expect(consumeFreshScmDetail()).toBeNull();
	});

	it("keeps a newer click for its own notice", () => {
		const open = openWindow();
		const first = click("file", "src/a.ts");
		vi.setSystemTime(CLICKED_AT + 10);
		const second = click("file", "src/b.ts");

		tellWindows(first);
		expect(localStorage.getItem(KEY)).toBe(second);
		tellWindows(second);
		open.close();

		expect(open.shown).toEqual([
			expect.objectContaining({ ref: "src/a.ts" }),
			expect.objectContaining({ ref: "src/b.ts" }),
		]);
		expect(localStorage.getItem(KEY)).toBeNull();
	});

	it("shows nothing for another key, a removal or a value it cannot read", () => {
		const open = openWindow();
		const clicked = click("file", "src/a.ts");

		tellWindows(clicked, "another-key");
		tellWindows(null);
		tellWindows("not a request");
		tellWindows(JSON.stringify({ kind: "folder", ref: "src" }));
		open.close();

		expect(open.shown).toEqual([]);
		expect(localStorage.getItem(KEY)).toBe(clicked);
	});

	it("shows nothing more once the window has closed", () => {
		const open = openWindow();
		open.close();

		tellWindows(click("file", "src/a.ts"));

		expect(open.shown).toEqual([]);
	});
});

describe("a stored value that is no request", () => {
	it("starts the window without a detail and is cleared", () => {
		localStorage.setItem(KEY, "not a request");

		expect(consumeFreshScmDetail()).toBeNull();
		expect(localStorage.getItem(KEY)).toBeNull();
	});
});
