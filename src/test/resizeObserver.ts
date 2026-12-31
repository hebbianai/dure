import { act } from "@testing-library/react";
import { vi } from "vitest";

/** Deliver a resize to the observer of a virtual row or its viewport. */
export function stubResizeObserver() {
	const observers = new Map<Element, () => void>();
	vi.stubGlobal(
		"ResizeObserver",
		class {
			constructor(
				private readonly report: (entries: { target: Element }[]) => void,
			) {}
			observe(target: Element) {
				observers.set(target, () => this.report([{ target }]));
			}
			unobserve(target: Element) {
				observers.delete(target);
			}
			disconnect() {}
		},
	);
	return (target: Element, height?: number) => {
		if (height !== undefined)
			Object.defineProperty(target, "offsetHeight", {
				configurable: true,
				value: height,
			});
		act(() => observers.get(target)!());
	};
}
