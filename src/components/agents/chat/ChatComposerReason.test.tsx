// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CHAT_COMPOSER_REASON_SHOW_MS, ChatComposerReason } from "@/components/agents/chat/ChatComposerShell";

afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("a composer's reason line", () => {
	it("shows a line that stands at once", () => {
		render(<ChatComposerReason id="why">The agent is working.</ChatComposerReason>);
		expect(screen.getByRole("status").textContent).toBe("The agent is working.");
		expect(screen.getByRole("status").id).toBe("why");
	});

	it("shows a line that comes up moving only once it has lasted, and none for what ended sooner", () => {
		vi.useFakeTimers();
		const lasting = render(<ChatComposerReason active>Sending…</ChatComposerReason>);
		act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS - 1));
		expect(screen.queryByRole("status")).toBeNull();
		act(() => void vi.advanceTimersByTime(1));
		expect(screen.getByRole("status").textContent).toBe("Sending…");
		lasting.unmount();
		const brief = render(<ChatComposerReason active>Sending…</ChatComposerReason>);
		act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS - 1));
		brief.unmount();
		act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS));
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("shows no moving line in a hidden page, takes a shown one away as the page hides, and counts anew once the page is seen", () => {
		vi.useFakeTimers();
		const hidden = vi.spyOn(document, "hidden", "get");
		const page = (isHidden: boolean) => {
			hidden.mockReturnValue(isHidden);
			act(() => void document.dispatchEvent(new Event("visibilitychange")));
		};
		try {
			render(<ChatComposerReason active>Sending…</ChatComposerReason>);
			act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS - 1));
			// The page hides just before the line was due: it does not come up there.
			page(true);
			act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS * 3));
			expect(screen.queryByRole("status")).toBeNull();
			page(false);
			act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS - 1));
			expect(screen.queryByRole("status")).toBeNull();
			act(() => void vi.advanceTimersByTime(1));
			expect(screen.getByRole("status").textContent).toBe("Sending…");
			// Shown, it goes with the page: none is left for the next showing.
			page(true);
			expect(screen.queryByRole("status")).toBeNull();
			page(false);
			expect(screen.queryByRole("status")).toBeNull();
			act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS));
			expect(screen.getByRole("status").textContent).toBe("Sending…");
		} finally {
			hidden.mockRestore();
		}
	});

	it("shows at once what a moving line turned into, and keeps a shown line as it starts to move", () => {
		vi.useFakeTimers();
		const line = render(<ChatComposerReason active>Sending…</ChatComposerReason>);
		expect(screen.queryByRole("status")).toBeNull();
		line.rerender(<ChatComposerReason>Sent. Waiting for it to appear.</ChatComposerReason>);
		expect(screen.getByRole("status").textContent).toBe("Sent. Waiting for it to appear.");
		line.rerender(<ChatComposerReason active>Sending…</ChatComposerReason>);
		expect(screen.getByRole("status").textContent).toBe("Sending…");
	});
});
