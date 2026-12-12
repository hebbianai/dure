// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useElementShown } from "@/components/common/useElementShown";

/** A ResizeObserver the test calls, and the box each element reports. */
const observers: (() => void)[] = [];
const box = { width: 300, height: 200 };
class TestResizeObserver {
	constructor(private readonly callback: () => void) {}
	observe() {
		observers.push(this.callback);
	}
	disconnect() {
		observers.splice(observers.indexOf(this.callback), 1);
	}
}

function Probe({ onShown }: { onShown: (shown: boolean) => void }) {
	const ref = useRef<HTMLDivElement>(null);
	onShown(useElementShown(ref));
	return <div ref={ref} />;
}

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	box.width = 300;
	box.height = 200;
});

describe("useElementShown", () => {
	it("follows whether the element takes up room", () => {
		vi.stubGlobal("ResizeObserver", TestResizeObserver);
		vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
			() =>
				({
					...box,
					x: 0,
					y: 0,
					top: 0,
					left: 0,
					right: box.width,
					bottom: box.height,
				}) as DOMRect,
		);
		const seen: boolean[] = [];
		render(<Probe onShown={(shown) => seen.push(shown)} />);
		expect(seen[seen.length - 1]).toBe(true);
		box.height = 0;
		act(() => {
			for (const observer of observers) observer();
		});
		expect(seen[seen.length - 1]).toBe(false);
		box.height = 200;
		act(() => {
			for (const observer of observers) observer();
		});
		expect(seen[seen.length - 1]).toBe(true);
	});

	it("says shown where nothing can measure it", () => {
		vi.stubGlobal("ResizeObserver", undefined);
		const seen: boolean[] = [];
		render(<Probe onShown={(shown) => seen.push(shown)} />);
		expect(seen[seen.length - 1]).toBe(true);
	});
});
