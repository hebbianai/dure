// @vitest-environment jsdom
import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useProviderCatalog } from "./useProviderCatalog";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";

const catalog = { models: codexModelCatalog };
const empty = { models: [] };

describe("useProviderCatalog", () => {
	it("shares an in-flight catalog between model and effort menus, then refreshes on the next open", async () => {
		let complete: (value: typeof catalog) => void = () => {};
		const source = {
			key: "backend-a:account-a",
			load: vi.fn(
				() =>
					new Promise<typeof catalog>((resolve) => {
						complete = resolve;
					}),
			),
		};
		const { result } = renderHook(() => useProviderCatalog(source));
		act(() => result.current.onOpenChange(true));
		act(() => result.current.onOpenChange(false));
		act(() => result.current.onOpenChange(true));
		expect(source.load).toHaveBeenCalledTimes(1);
		await act(async () => complete(catalog));
		expect(result.current.catalog).toEqual(catalog);
		act(() => result.current.onOpenChange(true));
		expect(source.load).toHaveBeenCalledTimes(2);
		await act(async () => complete(catalog));
	});

	it("starts a new credential scope immediately without letting the older request replace it", async () => {
		let completeOld: (value: typeof catalog) => void = () => {};
		const old = {
			key: "backend-a:account-a",
			load: vi.fn(
				() =>
					new Promise<typeof catalog>((resolve) => {
						completeOld = resolve;
					}),
			),
		};
		const next = {
			key: "backend-a:account-b",
			load: vi.fn().mockResolvedValue(empty),
		};
		const { result, rerender } = renderHook(
			({ source }) => useProviderCatalog(source),
			{ initialProps: { source: old } },
		);
		act(() => result.current.onOpenChange(true));
		rerender({ source: next });
		act(() => result.current.onOpenChange(true));
		await waitFor(() => expect(result.current.catalog).toEqual(empty));
		await act(async () => completeOld(catalog));
		expect(result.current.catalog).toEqual(empty);
		expect(next.load).toHaveBeenCalledTimes(1);
	});

	it("loads only on open, discards other credential scopes, and clears failed refreshes", async () => {
		let resolveOld: (value: typeof catalog) => void = () => {};
		const old = {
			key: "backend-a:account-a",
			load: vi.fn(
				() =>
					new Promise<typeof catalog>((resolve) => {
						resolveOld = resolve;
					}),
			),
		};
		const next = {
			key: "backend-b:account-b",
			load: vi.fn().mockResolvedValue(empty),
		};
		const { result, rerender } = renderHook(
			({ source }) => useProviderCatalog(source),
			{ initialProps: { source: old } },
		);
		expect(old.load).not.toHaveBeenCalled();
		act(() => result.current.onOpenChange(true));
		rerender({ source: next });
		await act(async () => resolveOld(catalog));
		expect(result.current.catalog).toBeUndefined();
		act(() => result.current.onOpenChange(true));
		await waitFor(() => expect(result.current.catalog).toEqual(empty));
		next.load.mockRejectedValueOnce(new Error("unavailable"));
		act(() => result.current.onOpenChange(true));
		await waitFor(() => expect(result.current.error).toBe(true));
		expect(result.current.catalog).toBeUndefined();
	});
});
