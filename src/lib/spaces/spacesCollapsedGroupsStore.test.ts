// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import {
	normalizeCollapsedKeys,
	toggleCollapsedKey,
	useSpacesCollapsedGroups,
} from "@/lib/spaces/spacesCollapsedGroupsStore";

describe("toggleCollapsedKey", () => {
	it("folds an open group and unfolds a folded one", () => {
		const folded = toggleCollapsedKey({}, '["project","p1"]');
		expect(folded).toEqual({ '["project","p1"]': true });
		expect(toggleCollapsedKey(folded, '["project","p1"]')).toEqual({});
	});

	it("leaves other groups untouched", () => {
		const state = { a: true as const };
		expect(toggleCollapsedKey(state, "b")).toEqual({ a: true, b: true });
		expect(toggleCollapsedKey({ a: true, b: true }, "a")).toEqual({ b: true });
	});
});

describe("normalizeCollapsedKeys", () => {
	it("keeps only entries that are literally true", () => {
		expect(
			normalizeCollapsedKeys({
				collapsed: { keep: true, drop: false, junk: "yes", nil: null },
			}),
		).toEqual({ keep: true });
	});

	it("starts every group open for a missing or malformed snapshot", () => {
		expect(normalizeCollapsedKeys(undefined)).toEqual({});
		expect(normalizeCollapsedKeys({ collapsed: 3 })).toEqual({});
		expect(normalizeCollapsedKeys("nope")).toEqual({});
	});
});

it.each([1, 2])(
	"loads version %i folds, keeping only Space folds on the next write",
	async (version) => {
		const key = "agent-ide-spaces-collapsed";
		const collapsed = {
			desk: true,
			unopened: true,
			'unopened ["project","p1"]': true,
		};
		localStorage.setItem(
			key,
			JSON.stringify({ version, state: { collapsed } }),
		);
		await useSpacesCollapsedGroups.persist.rehydrate();
		expect(useSpacesCollapsedGroups.getState().collapsed).toEqual({
			desk: true,
		});
		useSpacesCollapsedGroups.getState().toggle("second");
		await vi.waitFor(() => {
			expect(
				JSON.parse(localStorage.getItem(key) ?? "{}").state.collapsed,
			).toEqual({ desk: true, second: true });
		});
	},
);
