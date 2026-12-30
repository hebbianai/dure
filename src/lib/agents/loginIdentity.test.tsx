// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AccountLoginIdentity } from "@/lib/ipc";

const { readIdentity } = vi.hoisted(() => ({
	readIdentity: vi.fn<
		(provider: string, dir?: string) => Promise<AccountLoginIdentity>
	>(),
}));

vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	accountLoginIdentity: (provider: string, dir?: string) =>
		readIdentity(provider, dir),
}));

import {
	clearLoginIdentityCache,
	loginIdentityKey,
	useLoginIdentities,
	useLoginIdentity,
} from "@/lib/agents/loginIdentity";

afterEach(() => {
	cleanup();
	readIdentity.mockReset();
});

function deferred<T>() {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((res) => {
		resolve = res;
	});
	return { promise, resolve };
}

describe("loginIdentity response reversal", () => {
	it("prevents a stale in-flight signed-out response from poisoning useLoginIdentity after re-sign-in", async () => {
		const dir = "/accounts/claude-reversal-single";
		const first = deferred<AccountLoginIdentity>();
		const second = deferred<AccountLoginIdentity>();
		readIdentity
			.mockReturnValueOnce(first.promise)
			.mockReturnValueOnce(second.promise);

		const { result, unmount } = renderHook(() =>
			useLoginIdentity("claude", dir),
		);
		await waitFor(() => expect(readIdentity).toHaveBeenCalledTimes(1));

		// Re-sign-in invalidates the previous read before the first call resolves.
		act(() => clearLoginIdentityCache("claude", dir));
		await waitFor(() => expect(readIdentity).toHaveBeenCalledTimes(2));

		await act(async () => {
			second.resolve({
				status: "authenticated",
				email: "alex@example.com",
				plan: "Max",
			});
		});
		await waitFor(() =>
			expect(result.current).toEqual({
				status: "authenticated",
				email: "alex@example.com",
				plan: "Max",
			}),
		);

		// Late resolution of the pre-sign-in unauthenticated response must not overwrite state or cache.
		await act(async () => {
			first.resolve({ status: "unauthenticated", email: null, plan: null });
		});
		expect(result.current?.status).toBe("authenticated");
		unmount();

		const next = renderHook(() => useLoginIdentity("claude", dir));
		await waitFor(() => expect(next.result.current?.status).toBe("authenticated"));
		expect(readIdentity).toHaveBeenCalledTimes(2);
	});

	it("prevents a stale in-flight signed-out response from poisoning useLoginIdentities after re-sign-in", async () => {
		const dir = "/accounts/claude-reversal-multi";
		const first = deferred<AccountLoginIdentity>();
		const second = deferred<AccountLoginIdentity>();
		readIdentity
			.mockReturnValueOnce(first.promise)
			.mockReturnValueOnce(second.promise);

		const dirs = [dir];
		const key = loginIdentityKey("claude", dir);
		const { result, unmount } = renderHook(() =>
			useLoginIdentities("claude", dirs, true),
		);
		await waitFor(() => expect(readIdentity).toHaveBeenCalledTimes(1));

		act(() => clearLoginIdentityCache("claude", dir));
		await waitFor(() => expect(readIdentity).toHaveBeenCalledTimes(2));

		await act(async () => {
			second.resolve({
				status: "authenticated",
				email: "alex@example.com",
				plan: "Pro",
			});
		});
		await waitFor(() =>
			expect(result.current.identities.get(key)?.status).toBe("authenticated"),
		);

		await act(async () => {
			first.resolve({ status: "unauthenticated", email: null, plan: null });
		});
		expect(result.current.identities.get(key)?.status).toBe("authenticated");
		expect(result.current.signedInAt.get(key)).toBeTypeOf("number");
		unmount();

		// Next menu open reads the fresh authenticated cache without being poisoned.
		const next = renderHook(() => useLoginIdentities("claude", dirs, false));
		expect(next.result.current.identities.get(key)?.status).toBe("authenticated");
		expect(readIdentity).toHaveBeenCalledTimes(2);
	});

	it("discards persisted reads after invalidation while closed and on failed refresh", async () => {
		const dir = "/accounts/claude-invalidation-closed";
		const dirs = [dir];
		const key = loginIdentityKey("claude", dir);
		readIdentity.mockResolvedValueOnce({
			status: "unauthenticated",
			email: "old@example.com",
			plan: null,
		});

		const multi = renderHook(
			({ enabled }) => useLoginIdentities("claude", dirs, enabled),
			{ initialProps: { enabled: true } },
		);
		await waitFor(() =>
			expect(multi.result.current.identities.get(key)).toEqual({
				status: "unauthenticated",
				email: "old@example.com",
				plan: null,
			}),
		);

		// Menu closes, then sign-in invalidates the cache while useLoginIdentities is disabled.
		multi.rerender({ enabled: false });
		act(() => clearLoginIdentityCache("claude", dir));
		expect(multi.result.current.identities.get(key)).toBeUndefined();

		// A failed refresh after invalidation yields null instead of reviving the pre-sign-in snapshot.
		readIdentity.mockRejectedValueOnce(new Error("read failed"));
		multi.rerender({ enabled: true });
		await waitFor(() =>
			expect(multi.result.current.identities.get(key)).toBeNull(),
		);

		// Single-login hook also drops pre-invalidation identity if the post-sign-in read fails.
		const singleDir = "/accounts/claude-invalidation-single-fail";
		readIdentity
			.mockResolvedValueOnce({
				status: "unauthenticated",
				email: "stale@example.com",
				plan: null,
			})
			.mockRejectedValueOnce(new Error("read failed"));
		const single = renderHook(() => useLoginIdentity("claude", singleDir));
		await waitFor(() =>
			expect(single.result.current?.email).toBe("stale@example.com"),
		);
		act(() => clearLoginIdentityCache("claude", singleDir));
		await waitFor(() => expect(single.result.current).toBeNull());
	});
});
