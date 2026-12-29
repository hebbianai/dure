// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	type FocusCtxBroadcastTransport,
	type FocusCtxSnapshot,
	parseFocusCtxSnapshot,
	startFocusCtxBroadcast,
	useBroadcastFocusCtx,
} from "@/lib/scm/focusCtxBroadcast";
import { useStore } from "@/store";

function createMemoryTransport() {
	const focusListeners = new Set<(payload: unknown) => void>();
	const requestListeners = new Set<() => void>();
	const destroyedListeners = new Set<() => void>();
	const emitted: Array<FocusCtxSnapshot | null> = [];
	const transport: FocusCtxBroadcastTransport = {
		async emitFocus(payload) {
			emitted.push(payload);
			for (const listener of focusListeners) listener(payload);
		},
		async listenFocus(listener) {
			focusListeners.add(listener);
			return () => focusListeners.delete(listener);
		},
		async emitRequest() {
			for (const listener of requestListeners) listener();
		},
		async listenRequests(listener) {
			requestListeners.add(listener);
			return () => requestListeners.delete(listener);
		},
		async listenMainWindowDestroyed(listener) {
			destroyedListeners.add(listener);
			return () => destroyedListeners.delete(listener);
		},
	};
	return {
		transport,
		emitted,
		destroyMain() {
			for (const listener of destroyedListeners) listener();
		},
	};
}

describe("parseFocusCtxSnapshot", () => {
	it("정상 페이로드를 파싱한다", () => {
		const raw = JSON.stringify({
			key: "term:s1",
			cwd: "/repo",
			source: "local",
			label: "repo",
		});
		expect(parseFocusCtxSnapshot(raw)).toEqual({
			key: "term:s1",
			agentId: undefined,
			cwd: "/repo",
			source: "local",
			hostId: undefined,
			label: "repo",
		});
	});

	it("null 방송(포커스 없음)·부재·손상은 null", () => {
		expect(parseFocusCtxSnapshot("null")).toBeNull();
		expect(parseFocusCtxSnapshot(null)).toBeNull();
		expect(parseFocusCtxSnapshot("{broken")).toBeNull();
		expect(
			parseFocusCtxSnapshot(
				JSON.stringify({ cwd: 1, label: "x", source: "local" }),
			),
		).toBeNull();
		expect(
			parseFocusCtxSnapshot(
				JSON.stringify({ cwd: "/a", label: "a", source: "ftp" }),
			),
		).toBeNull();
	});

	it("ssh 컨텍스트의 hostId와 agentId를 보존한다", () => {
		const raw = JSON.stringify({
			cwd: "/srv",
			source: "ssh",
			hostId: "h1",
			agentId: "agent-42",
			label: "srv",
		});
		const parsed = parseFocusCtxSnapshot(raw);
		expect(parsed?.hostId).toBe("h1");
		expect(parsed?.agentId).toBe("agent-42");
	});

	it("parses object payloads from the main-window event mirror", () => {
		expect(
			parseFocusCtxSnapshot({
				cwd: "/repo",
				source: "local",
				agentId: "agent-7",
				label: "repo",
			}),
		).toEqual({
			key: undefined,
			agentId: "agent-7",
			cwd: "/repo",
			source: "local",
			hostId: undefined,
			label: "repo",
		});
	});
});

describe("focus context broadcast over events", () => {
	beforeEach(() => {
		localStorage.clear();
		useStore.setState({ focusCtx: null });
	});

	afterEach(() => {
		cleanup();
		useStore.setState({ focusCtx: null });
	});

	it("publishes, answers late followers, clears on null/destroy, isolates unmounts, and never touches localStorage", async () => {
		const setItemSpy = vi.spyOn(localStorage, "setItem");
		const bus = createMemoryTransport();
		const first: FocusCtxSnapshot = {
			key: "agent:a1",
			agentId: "a1",
			cwd: "/repo/a",
			source: "local",
			label: "repo-a",
		};
		const second: FocusCtxSnapshot = {
			key: "agent:a2",
			agentId: "a2",
			cwd: "/srv/b",
			source: "ssh",
			hostId: "host-1",
			label: "repo-b",
		};
		useStore.setState({ focusCtx: first });
		const stop = startFocusCtxBroadcast(bus.transport);

		try {
			// Two independent followers mount after initial publish and receive `first` via request.
			const followerA = renderHook(() => useBroadcastFocusCtx(bus.transport));
			const followerB = renderHook(() => useBroadcastFocusCtx(bus.transport));
			await act(async () => {
				await Promise.resolve();
			});
			expect(followerA.result.current).toEqual(first);
			expect(followerB.result.current).toEqual(first);

			// Unmounting followerA must not clear followerB's state.
			followerA.unmount();
			expect(followerB.result.current).toEqual(first);

			// Focus changes propagate including `agentId`.
			await act(async () => {
				useStore.setState({ focusCtx: second });
				await Promise.resolve();
			});
			expect(followerB.result.current).toEqual(second);

			// Null clears follower; re-setting restores; main window destroy clears.
			await act(async () => {
				useStore.setState({ focusCtx: null });
				await Promise.resolve();
			});
			expect(followerB.result.current).toBeNull();

			await act(async () => {
				useStore.setState({ focusCtx: first });
				await Promise.resolve();
			});
			expect(followerB.result.current).toEqual(first);

			await act(async () => {
				bus.destroyMain();
			});
			expect(followerB.result.current).toBeNull();

			// Zero localStorage writes occurred across the entire lifecycle.
			expect(setItemSpy).not.toHaveBeenCalled();
		} finally {
			stop();
			setItemSpy.mockRestore();
		}
	});
});
