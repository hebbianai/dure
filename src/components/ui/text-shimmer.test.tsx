// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { shimmerPosition } from "@/lib/ui/textShimmer";

const reducedMotion = (matches: boolean) =>
	vi.stubGlobal("matchMedia", () => ({ matches }));
const position = (element: Element) =>
	(element as HTMLElement).style.backgroundPosition;

beforeEach(() => {
	vi.useFakeTimers();
	reducedMotion(false);
});
afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	vi.useRealTimers();
});

describe("TextShimmer", () => {
	it("moves the light in 24 steps of 100 ms and starts over", () => {
		expect(shimmerPosition(0)).toBe("130% 0");
		expect(shimmerPosition(99)).toBe("130% 0");
		expect(shimmerPosition(1_200)).toBe("50% 0");
		expect(Number.parseFloat(shimmerPosition(2_399))).toBeCloseTo(-23.33);
		expect(shimmerPosition(2_400)).toBe("130% 0");

		const { getByText } = render(<TextShimmer>Working</TextShimmer>);
		act(() => vi.advanceTimersByTime(1_200));
		expect(position(getByText("Working"))).toBe("50% 0px");
	});

	it("needs one timer for any number of texts, and none once they are gone", () => {
		const { rerender, unmount } = render(
			<>
				<TextShimmer>One</TextShimmer>
				<TextShimmer>Two</TextShimmer>
			</>,
		);
		expect(vi.getTimerCount()).toBe(1);
		rerender(<TextShimmer>One</TextShimmer>);
		expect(vi.getTimerCount()).toBe(1);
		unmount();
		expect(vi.getTimerCount()).toBe(0);
	});

	it("leaves plain text behind when the work ends", () => {
		const text = (active: boolean) => (
			<TextShimmer active={active} className="truncate">
				Ran 3 commands
			</TextShimmer>
		);
		const { getByText, rerender } = render(text(true));
		act(() => vi.advanceTimersByTime(500));
		rerender(text(false));
		const element = getByText("Ran 3 commands");
		expect(element.className).toBe("truncate");
		expect(position(element)).toBe("");
		expect(vi.getTimerCount()).toBe(0);
	});

	it("rests where nobody sees it: a hidden Space, a hidden window, reduced motion", () => {
		const { getByText } = render(
			<>
				<div role="tabpanel" aria-hidden="true">
					<TextShimmer>Elsewhere</TextShimmer>
				</div>
				<TextShimmer>Here</TextShimmer>
			</>,
		);
		act(() => vi.advanceTimersByTime(600));
		expect(position(getByText("Elsewhere"))).toBe("");
		expect(position(getByText("Here"))).toBe("90% 0px");

		const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
		act(() => vi.advanceTimersByTime(600));
		expect(position(getByText("Here"))).toBe("90% 0px");
		hidden.mockRestore();
		reducedMotion(true);
		act(() => vi.advanceTimersByTime(600));
		expect(position(getByText("Here"))).toBe("90% 0px");
		reducedMotion(false);
		act(() => vi.advanceTimersByTime(600));
		expect(position(getByText("Here"))).toBe("130% 0px");
	});
});
