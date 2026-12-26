// @vitest-environment jsdom
import { act, renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { secretCalls } from "@/lib/ipc/personalWorkspace";
import { secretWorkspaceOpened, useSecretEnd, whenShown } from "@/lib/team/direct/secretEnds";

vi.mock("@/lib/ipc/personalWorkspace", () => ({ secretCalls: { notices: vi.fn(), told: vi.fn() } }));

it("leaves the queue on the cards until the corner is free and acknowledges only after input on a visible window", async () => {
	const first = { conversation: "a", seq: 1, agent: "Writer" };
	const second = { ...first, seq: 2, agent: "Editor" };
	vi.mocked(secretCalls.notices).mockResolvedValueOnce({ notices: [first, second] })
		.mockResolvedValueOnce({ notices: [second] }).mockResolvedValue({ notices: [] });
	vi.mocked(secretCalls.told).mockResolvedValue({ schemaVersion: 1 });
	secretWorkspaceOpened();
	const { result, rerender, unmount } = renderHook((open) => useSecretEnd(open), { initialProps: false });
	expect(secretCalls.notices).not.toHaveBeenCalled();
	rerender(true);
	await waitFor(() => expect(result.current?.agent).toBe(first.agent));
	const notice = result.current;
	expect(notice?.agent).toBe(first.agent);
	expect(secretCalls.notices).toHaveBeenCalledOnce();
	let scroll!: (entry: { isIntersecting: boolean }[]) => void;
	vi.stubGlobal("IntersectionObserver", class {
		constructor(callback: typeof scroll) { scroll = callback; }
		observe() {}
		disconnect() {}
	});
	const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
	try {
		whenShown(notice!.shown)(document.body);
		scroll([{ isIntersecting: false }]);
		scroll([{ isIntersecting: true }]);
		expect(secretCalls.told).not.toHaveBeenCalled();
		window.dispatchEvent(new Event("click"));
		expect(secretCalls.told).not.toHaveBeenCalled();
		visibility.mockReturnValue("visible");
		scroll([{ isIntersecting: false }]);
		window.dispatchEvent(new Event("wheel"));
		expect(secretCalls.told).not.toHaveBeenCalled();
		scroll([{ isIntersecting: true }]);
		window.dispatchEvent(new Event("scroll"));
		expect(secretCalls.told).not.toHaveBeenCalled();
		window.dispatchEvent(new Event("keydown"));
		expect(secretCalls.told).toHaveBeenCalledWith("a", 1);
		notice?.shown();
		expect(secretCalls.told).toHaveBeenCalledOnce();
		await act(async () => notice?.dismiss());
		await waitFor(() => expect(result.current?.agent).toBe(second.agent));
		rerender(false);
		expect(result.current).toBeUndefined();
		// While blocked the person opened the second card elsewhere.
		rerender(true);
		await waitFor(() => expect(secretCalls.notices).toHaveBeenCalledTimes(3));
		expect(result.current).toBeUndefined();
		expect(secretCalls.told).toHaveBeenCalledOnce();
	} finally {
		unmount();
		visibility.mockRestore();
		vi.unstubAllGlobals();
	}
});

it("acknowledges a dismissal even before the window input handler", async () => {
	vi.mocked(secretCalls.notices).mockResolvedValueOnce({ notices: [{ conversation: "b", seq: 3, agent: "Mint" }] })
		.mockResolvedValue({ notices: [] });
	vi.mocked(secretCalls.told).mockResolvedValue({ schemaVersion: 1 });
	secretWorkspaceOpened();
	const { result, unmount } = renderHook(() => useSecretEnd(true));
	await waitFor(() => expect(result.current?.agent).toBe("Mint"));
	await act(async () => result.current?.dismiss());
	expect(secretCalls.told).toHaveBeenCalledWith("b", 3);
	unmount();
});
