// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { renderToString } from "react-dom/server";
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

function RenderedLogins() {
	useLoginIdentity("claude", "/accounts/render");
	useLoginIdentities("claude", [undefined], true);
	return null;
}

describe("shared login identity", () => {
	const signedOut = { status: "unauthenticated", email: "old@example.com", plan: null } as const;
	const signedIn = { status: "authenticated", email: "new@example.com", plan: "Max" } as const;

	it("does not start a read during render", () => {
		renderToString(<RenderedLogins />);
		expect(readIdentity).not.toHaveBeenCalled();
	});

	it("keeps a same-login sign-in when an ordinary refresh after the TTL fails", async () => {
		const dir = "/accounts/claude-expired-cache";
		const clock = vi.spyOn(Date, "now");
		try {
			readIdentity.mockResolvedValueOnce(signedIn).mockRejectedValueOnce(new Error("offline"));
			const first = renderHook(() => useLoginIdentity("claude", dir));
			await waitFor(() => expect(first.result.current).toEqual(signedIn));
			clock.mockReturnValue(Date.now() + 21_000);
			const second = renderHook(() => useLoginIdentity("claude", dir));
			await act(async () => {});
			expect(readIdentity).toHaveBeenCalledTimes(2);
			expect(first.result.current).toEqual(signedIn);
			expect(second.result.current).toEqual(signedIn);
		} finally {
			clock.mockRestore();
		}
	});

	it("shares one pending read across three views and ignores repeated focus while checking", async () => {
		const dir = "/accounts/claude-shared";
		const key = loginIdentityKey("claude", dir);
		const first = deferred<AccountLoginIdentity>();
		const next = deferred<AccountLoginIdentity>();
		readIdentity.mockReturnValue(first.promise);
		const popover = renderHook(() => useLoginIdentity("claude", dir));
		const settings = renderHook(() => useLoginIdentity("claude", dir));
		const menu = renderHook(() => useLoginIdentities("claude", [dir, dir], true));
		expect(readIdentity).toHaveBeenCalledTimes(1);
		await act(async () => first.resolve(signedOut));
		expect(menu.result.current.identities.get(key)).toEqual(signedOut);
		readIdentity.mockReturnValue(next.promise);
		act(() => {
			window.dispatchEvent(new Event("focus"));
			window.dispatchEvent(new Event("focus"));
		});
		expect(readIdentity).toHaveBeenCalledTimes(2);
		// The click that focused the window may be on the Sign in it shows.
		expect(settings.result.current).toEqual(signedOut);
		expect(menu.result.current.identities.get(key)).toEqual(signedOut);
		await act(async () => next.resolve(signedIn));
		expect(popover.result.current).toEqual(signedIn);
		expect(settings.result.current).toEqual(signedIn);
		expect(menu.result.current.identities.get(key)).toEqual(signedIn);
		act(() => void window.dispatchEvent(new Event("focus")));
		expect(readIdentity).toHaveBeenCalledTimes(2);
	});

	it("rechecks sign-out on reopen, clears it while pending and caches the new sign-in", async () => {
		const dir = "/accounts/claude-reopen";
		const pending = deferred<AccountLoginIdentity>();
		readIdentity.mockResolvedValueOnce(signedOut).mockReturnValueOnce(pending.promise);
		const first = renderHook(() => useLoginIdentity("claude", dir));
		await waitFor(() => expect(first.result.current).toEqual(signedOut));
		first.unmount();
		const second = renderHook(() => useLoginIdentity("claude", dir));
		expect(second.result.current).toBeUndefined();
		expect(readIdentity).toHaveBeenCalledTimes(2);
		await act(async () => pending.resolve(signedIn));
		expect(second.result.current).toEqual(signedIn);
		second.unmount();
		const third = renderHook(() => useLoginIdentity("claude", dir));
		expect(third.result.current).toEqual(signedIn);
		expect(readIdentity).toHaveBeenCalledTimes(2);
	});

	it("does not restore a sign-out when a menu recheck fails", async () => {
		const dir = "/accounts/claude-failed";
		const key = loginIdentityKey("claude", dir);
		readIdentity.mockResolvedValueOnce(signedOut).mockRejectedValueOnce(new Error("offline"));
		const single = renderHook(() => useLoginIdentity("claude", dir));
		await waitFor(() => expect(single.result.current).toEqual(signedOut));
		const menu = renderHook(() => useLoginIdentities("claude", [dir], true));
		await waitFor(() => expect(menu.result.current.identities.get(key)).toBeNull());
		expect(single.result.current).toBeNull();
		expect(readIdentity).toHaveBeenCalledTimes(2);
	});

	it("drops a shown sign-out when the check on focus fails", async () => {
		const dir = "/accounts/claude-focus-failed";
		readIdentity.mockResolvedValueOnce(signedOut).mockRejectedValueOnce(new Error("offline"));
		const view = renderHook(() => useLoginIdentity("claude", dir));
		await waitFor(() => expect(view.result.current).toEqual(signedOut));
		act(() => void window.dispatchEvent(new Event("focus")));
		await waitFor(() => expect(view.result.current).toBeNull());
	});

	it("keeps the latest read across views when the answers arrive in reverse order", async () => {
		const dir = "/accounts/claude-shared-order";
		const key = loginIdentityKey("claude", dir);
		const earlier = deferred<AccountLoginIdentity>();
		const later = deferred<AccountLoginIdentity>();
		readIdentity.mockReturnValueOnce(earlier.promise).mockReturnValue(later.promise);
		const single = renderHook(() => useLoginIdentity("claude", dir));
		const menu = renderHook(() => useLoginIdentities("claude", [dir], false));
		act(() => clearLoginIdentityCache("claude", dir));
		await act(async () => later.resolve(signedIn));
		await act(async () => earlier.resolve(signedOut));
		expect(single.result.current).toEqual(signedIn);
		expect(menu.result.current.identities.get(key)).toEqual(signedIn);
		expect(readIdentity).toHaveBeenCalledTimes(2);
	});
});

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
