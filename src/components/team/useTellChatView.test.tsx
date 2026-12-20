// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const said = vi.hoisted(() => vi.fn());
vi.mock("@/lib/team/chatViews", () => ({ sayChatView: said }));
const focus = vi.hoisted(() => ({
	focused: true,
	listener: undefined as ((focused: boolean) => void) | undefined,
}));
vi.mock("@/lib/workspace/window/currentWindowFocus", () => ({
	currentWindowIsFocused: () => focus.focused,
	subscribeCurrentWindowFocus: (listener: (focused: boolean) => void) => {
		focus.listener = listener;
		listener(focus.focused);
		return () => {
			focus.listener = undefined;
		};
	},
}));

import { useTellChatView } from "@/components/team/useTellChatView";
import type { ChatView } from "@/lib/team/chatViews";

const view: ChatView = {
	organization: "studio",
	conversation: "design",
	latest: true,
};

function setVisibility(state: "visible" | "hidden") {
	Object.defineProperty(document, "visibilityState", {
		configurable: true,
		get: () => state,
	});
	document.dispatchEvent(new Event("visibilitychange"));
}

afterEach(() => {
	cleanup();
	said.mockClear();
	focus.focused = true;
	setVisibility("visible");
});

describe("useTellChatView", () => {
	it("tells what shows while the window has focus and its page shows, and nothing otherwise", () => {
		const { rerender } = renderHook(({ shown }) => useTellChatView(shown), {
			initialProps: { shown: view },
		});
		expect(said).toHaveBeenLastCalledWith(view);
		act(() => focus.listener?.(false));
		expect(said).toHaveBeenLastCalledWith(null);
		act(() => focus.listener?.(true));
		expect(said).toHaveBeenLastCalledWith(view);
		act(() => setVisibility("hidden"));
		expect(said).toHaveBeenLastCalledWith(null);
		act(() => setVisibility("visible"));
		const scrolledUp = { ...view, latest: false };
		rerender({ shown: scrolledUp });
		expect(said).toHaveBeenLastCalledWith(scrolledUp);
	});

	it("tells the same view once, however often it is drawn", () => {
		const { rerender } = renderHook(({ shown }) => useTellChatView(shown), {
			initialProps: { shown: view },
		});
		rerender({ shown: { ...view } });
		rerender({ shown: { ...view } });
		expect(said.mock.calls.filter(([told]) => told !== null)).toHaveLength(1);
	});

	it("tells nothing once the view is gone or the page goes", () => {
		const { unmount } = renderHook(() => useTellChatView(view));
		act(() => {
			window.dispatchEvent(new Event("pagehide"));
		});
		expect(said).toHaveBeenLastCalledWith(null);
		said.mockClear();
		unmount();
		expect(said).toHaveBeenLastCalledWith(null);
	});

	it("says the person sees the newest message only as alerts take it: focus, a page that shows, and the end on screen", () => {
		const { result, rerender } = renderHook(({ shown }) => useTellChatView(shown), {
			initialProps: { shown: view },
		});
		expect(result.current).toBe(true);
		act(() => focus.listener?.(false));
		expect(result.current).toBe(false);
		act(() => focus.listener?.(true));
		act(() => setVisibility("hidden"));
		expect(result.current).toBe(false);
		act(() => setVisibility("visible"));
		expect(result.current).toBe(true);
		rerender({ shown: { ...view, latest: false } });
		expect(result.current).toBe(false);
	});
});
