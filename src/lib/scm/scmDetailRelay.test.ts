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
/** When the page of the window under test began to load. Only `Date` is
 *  faked, so this is the page's real start and each test places its clicks
 *  and the moment the window is ready around it. */
const PAGE_STARTED_AT = Math.floor(performance.timeOrigin);

/** A click, `msBeforePage` before the window's page began to load (negative:
 *  while the page was loading). Gives what it left in storage. */
function click(kind: "file" | "commit", ref: string, msBeforePage = 300, project = repo) {
	vi.setSystemTime(PAGE_STARTED_AT - msBeforePage);
	openScmDetailInWindow(kind, project, ref);
	return localStorage.getItem(KEY);
}

/** The window is ready, `loadMs` after its page began to load: what it starts with. */
function windowReady(loadMs = 1_500) {
	vi.setSystemTime(PAGE_STARTED_AT + loadMs);
	return consumeFreshScmDetail();
}

/** A window that is open: what it was told to show, and how to close it. */
function openWindow() {
	const shown: unknown[] = [];
	return { shown, close: onScmDetail((request) => shown.push(request)) };
}

/** The browser tells the other windows what was written to storage. */
function tellWindows(newValue: string | null, key = KEY) {
	window.dispatchEvent(new StorageEvent("storage", { key, newValue }));
}

beforeEach(() => {
	localStorage.clear();
	vi.mocked(openSourceControlWindow).mockClear();
	vi.useFakeTimers({ now: PAGE_STARTED_AT, toFake: ["Date"] });
});
afterEach(() => vi.useRealTimers());

describe("a row clicked in the sidebar's source control", () => {
	it("opens the window, which starts with the file that was clicked", () => {
		click("file", "src/a.ts");

		expect(openSourceControlWindow).toHaveBeenCalledTimes(1);
		expect(windowReady()).toMatchObject({
			kind: "file",
			ref: "src/a.ts",
			project: { name: "Repo", path: "/repo", kind: "local" },
		});
	});

	it("carries the server of a repository that is on one", () => {
		click("commit", "abc123", 300, { ...repo, kind: "ssh", sshHostId: "host-1" } as Project);

		expect(windowReady()).toMatchObject({
			kind: "commit",
			project: { path: "/repo", kind: "ssh", sshHostId: "host-1" },
		});
	});

	it.each([
		["a second", 1_000],
		["most of a minute", 45_000],
		["ten minutes", 10 * 60_000],
	])("starts the window with that file when its page took %s to load", (_, loadMs) => {
		click("file", "src/a.ts");

		expect(windowReady(loadMs)).toMatchObject({ kind: "file", ref: "src/a.ts" });
	});

	it.each([
		["a second", 1_000],
		["eleven seconds", 11_000],
		["twenty-five seconds", 25_000],
	])("starts the window with that file when the window came %s after the click", (_, cameAfterMs) => {
		click("file", "src/a.ts", cameAfterMs);

		expect(windowReady(60_000)).toMatchObject({ kind: "file", ref: "src/a.ts" });
	});

	it("starts the window with a commit clicked while its page was still loading", () => {
		click("file", "src/a.ts");
		click("commit", "abc123", -20_000);

		expect(windowReady(40_000)).toMatchObject({ kind: "commit", ref: "abc123" });
	});

	it("is for one window: a window opened right afterwards starts without it", () => {
		click("file", "src/a.ts");
		expect(windowReady()).not.toBeNull();

		expect(windowReady(2_000)).toBeNull();
	});

	it("is not for a window that came a minute after a click no window took", () => {
		click("file", "src/a.ts", 60_000);

		expect(windowReady()).toBeNull();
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
		expect(windowReady()).toBeNull();
	});

	it("keeps a newer click for its own notice", () => {
		const open = openWindow();
		const first = click("file", "src/a.ts", 300);
		const second = click("file", "src/b.ts", 290);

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

		expect(windowReady()).toBeNull();
		expect(localStorage.getItem(KEY)).toBeNull();
	});
});
