// @vitest-environment jsdom
import { act, renderHook, cleanup } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { LocalFolderSuggestion } from "@/lib/spaces/localFolderSuggestions";
const mocks = vi.hoisted(() => ({ search: vi.fn() }));
vi.mock("@/lib/spaces/localProjectSearch", () => ({
	searchLocalProjects: mocks.search,
}));
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { useLocalProjectSearch } from "./useLocalProjectSearch";

beforeEach(() => {
	vi.useFakeTimers();
	mocks.search.mockReset();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

it("debounces typing and ignores an older search that finishes after the current query", async () => {
	let finishOld!: (results: LocalFolderSuggestion[]) => void;
	mocks.search
		.mockReturnValueOnce(
			new Promise((resolve) => {
				finishOld = resolve;
			}),
		)
		.mockResolvedValueOnce([]);
	const { result, rerender } = renderHook(
		({ query }) => useLocalProjectSearch(true, query),
		{ initialProps: { query: "a" } },
	);
	rerender({ query: "atlas" });
	await act(async () => {
		await vi.advanceTimersByTimeAsync(200);
	});
	expect(mocks.search).toHaveBeenCalledTimes(1);
	expect(mocks.search).toHaveBeenCalledWith("atlas");
	rerender({ query: "new" });
	await act(async () => {
		await vi.advanceTimersByTimeAsync(200);
	});
	await act(async () => {
		finishOld([
			{
				path: "/atlas",
				name: "atlas",
				isRepo: true,
				sessionCount: 0,
				lastMtime: 0,
			},
		]);
	});
	expect(result.current).toMatchObject({ results: [], loading: false, error: false });
	rerender({ query: "" });
	expect(result.current.loading).toBe(false);
});

it("exposes failure separately from an empty result and clears it with the query", async () => {
	mocks.search.mockRejectedValueOnce(new Error("unavailable"));
	const { result, rerender } = renderHook(
		({ query }) => useLocalProjectSearch(true, query),
		{ initialProps: { query: "atlas" } },
	);
	await act(async () => {
		await vi.advanceTimersByTimeAsync(200);
	});
	expect(result.current.error).toBe(true);
	rerender({ query: "" });
	expect(result.current.error).toBe(false);
});

it("looks at a server's folder on Windows only once the person has pressed Enter", async () => {
	setDesktopPlatform("windows");
	mocks.search.mockResolvedValue([]);
	const { result, rerender } = renderHook(
		({ query }) => useLocalProjectSearch(true, query),
		{ initialProps: { query: "\\\\files\\team" } },
	);
	const wait = () => act(async () => { await vi.advanceTimersByTimeAsync(1000); });
	await wait();
	rerender({ query: "//files/team" });
	await wait();
	expect(mocks.search).not.toHaveBeenCalled();
	expect(result.current).toMatchObject({ loading: false, waitsForEnter: true, server: "files" });

	act(() => result.current.enter());
	expect(result.current).toMatchObject({ loading: true, waitsForEnter: false, server: undefined });
	await wait();
	expect(mocks.search.mock.calls).toEqual([["//files/team"]]);

	// Another folder there is another question.
	rerender({ query: "//files/team/a" });
	await wait();
	expect(mocks.search).toHaveBeenCalledTimes(1);
	rerender({ query: "C:\\work" });
	await wait();
	expect(mocks.search).toHaveBeenLastCalledWith("C:\\work");
});
