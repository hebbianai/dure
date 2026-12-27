// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const app = vi.hoisted(() => ({
	told: [] as unknown[],
	listeners: new Set<(event: { payload: unknown }) => void>(),
}));
vi.mock("@/lib/platform/tauriBridge", () => ({
	emitWhenReady: async (_event: string, payload: unknown) => {
		app.told.push(payload);
	},
	listenWhenReady: async (
		_event: string,
		listener: (event: { payload: unknown }) => void,
	) => {
		app.listeners.add(listener);
		return () => app.listeners.delete(listener);
	},
}));

import {
	applyAutomaticPaneTitle,
	followPaneTitleOverridesOfOtherWindows,
	normalizePaneTitleOverrides,
	renamePaneTitle,
	usePaneTitleOverrides,
} from "@/lib/workspace/pane/paneTitleOverrideStore";

const KEY = "agent-ide-pane-title-overrides";
const stored = (): Record<string, unknown> =>
	JSON.parse(localStorage.getItem(KEY) ?? "null")?.state?.overrides ?? {};
const here = () => usePaneTitleOverrides.getState().overrides;
function otherWindowWrites(overrides: Record<string, unknown>, heard = true) {
	localStorage.setItem(KEY, JSON.stringify({ state: { overrides }, version: 1 }));
	if (heard) window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
}
function toldByApp() {
	for (const listener of app.listeners) {
		listener({ payload: { source: "another", store: KEY } });
	}
}

describe("normalizePaneTitleOverrides", () => {
	it("keeps bounded title/fallback pairs and drops damaged entries", () => {
		expect(
			normalizePaneTitleOverrides({
				"agent:a": { title: " QA ", fallback: "repo" },
				blank: { title: "", fallback: "repo" },
				missingFallback: { title: "name" },
				junk: null,
			}),
		).toEqual({ "agent:a": { title: "QA", fallback: "repo" } });
	});
});

describe("pane title overrides", () => {
	beforeEach(() => usePaneTitleOverrides.setState({ overrides: {} }));

	it("survives automatic title updates and restores the latest automatic title", () => {
		const api = {
			id: "agent:a",
			title: "repo",
			setTitle: vi.fn<(title: string) => void>(),
		};

		renamePaneTitle(api, "Release QA");
		applyAutomaticPaneTitle(api, "new-cwd");
		expect(api.setTitle).toHaveBeenLastCalledWith("Release QA");
		expect(usePaneTitleOverrides.getState().overrides[api.id]).toEqual({
			title: "Release QA",
			fallback: "new-cwd",
		});

		renamePaneTitle(api, "");
		expect(api.setTitle).toHaveBeenLastCalledWith("new-cwd");
		expect(usePaneTitleOverrides.getState().overrides).toEqual({});
	});
});

describe("pane title overrides in several running windows", () => {
	let stop: () => void;
	const theirs = { title: "Popout title", fallback: "b" };

	beforeEach(async () => {
		localStorage.clear();
		await usePaneTitleOverrides.persist.rehydrate();
		const read = vi.spyOn(usePaneTitleOverrides.persist, "rehydrate");
		stop = followPaneTitleOverridesOfOtherWindows();
		await vi.waitFor(() => expect(read).toHaveBeenCalled());
		read.mockRestore();
	});

	afterEach(() => stop());

	it("picks up a rename made in another window and clears when it clears", async () => {
		otherWindowWrites({ "term:b": theirs });
		await vi.waitFor(() => expect(here()).toEqual({ "term:b": theirs }));
		otherWindowWrites({});
		await vi.waitFor(() => expect(here()).toEqual({}));
	});

	it("picks up another window's rename when only the app broadcast arrives", async () => {
		otherWindowWrites({ "term:b": theirs }, false);
		toldByApp();
		await vi.waitFor(() => expect(here()).toEqual({ "term:b": theirs }));
	});

	it("notifies other windows and merges concurrent renames key by key", async () => {
		app.told.length = 0;
		otherWindowWrites({ "term:b": theirs }, false);
		usePaneTitleOverrides.getState().setOverride("term:a", "Main title", "a");
		await vi.waitFor(() =>
			expect(app.told).toContainEqual(expect.objectContaining({ store: KEY })),
		);
		await expect.poll(() => Object.keys(stored()).sort()).toEqual(["term:a", "term:b"]);
	});
});
