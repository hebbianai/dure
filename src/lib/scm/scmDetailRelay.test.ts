// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	consumeFreshScmDetail,
	onScmDetail,
	openScmDetailInWindow,
} from "@/lib/scm/scmDetailRelay";
import type { Project } from "@/types";

vi.mock("@/lib/workspace/window/windows", () => ({
	openSourceControlWindow: vi.fn(async () => {}),
}));

const repo = { id: "p", name: "Repo", path: "/repo", kind: "local" } as Project;
const CLICKED_AT = Date.UTC(2026, 0, 1);

/** The source control window is ready: its page began to load `startedMs`
 *  after the click and took `loadMs`. Gives what it opens with. */
function windowReady(startedMs: number, loadMs: number) {
	vi.setSystemTime(CLICKED_AT + startedMs + loadMs);
	return consumeFreshScmDetail(CLICKED_AT + startedMs);
}

beforeEach(() => {
	localStorage.clear();
	vi.useFakeTimers({ now: CLICKED_AT });
});
afterEach(() => vi.useRealTimers());

describe("a row clicked in the sidebar's source control", () => {
	it("opens the window with the file that was clicked", () => {
		openScmDetailInWindow("file", repo, "src/a.ts");
		expect(windowReady(300, 1_500)).toMatchObject({
			kind: "file",
			ref: "src/a.ts",
			project: { name: "Repo", path: "/repo", kind: "local" },
		});
	});

	it("opens it with that file however long the window took to load", () => {
		openScmDetailInWindow("file", repo, "src/a.ts");
		expect(windowReady(300, 25_000)).toMatchObject({ kind: "file", ref: "src/a.ts" });
	});

	it("opens it with a commit clicked while the window was still loading", () => {
		const pageStartedAt = CLICKED_AT - 15_000;
		openScmDetailInWindow("commit", repo, "abc123");
		vi.setSystemTime(CLICKED_AT + 5_000);
		expect(consumeFreshScmDetail(pageStartedAt)).toMatchObject({
			kind: "commit",
			ref: "abc123",
		});
	});

	it("opens a window without it when the click was long before that window", () => {
		openScmDetailInWindow("file", repo, "src/a.ts");
		expect(windowReady(60_000, 1_500)).toBeNull();
	});

	it("reaches a window that is already open", () => {
		const shown: unknown[] = [];
		const stop = onScmDetail((request) => shown.push(request));
		openScmDetailInWindow("commit", repo, "abc123");
		// The browser tells the other window of the click.
		window.dispatchEvent(
			new StorageEvent("storage", {
				key: "agent-ide-scm-detail",
				newValue: localStorage.getItem("agent-ide-scm-detail"),
			}),
		);
		stop();
		expect(shown).toEqual([expect.objectContaining({ kind: "commit", ref: "abc123" })]);
	});
});
