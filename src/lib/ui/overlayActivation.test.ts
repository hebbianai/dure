// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useOverlayActivation } from "@/lib/ui/overlayActivation";

describe("useOverlayActivation", () => {
	it("numbers every opening and closes until the next one", () => {
		const { result } = renderHook(() =>
			useOverlayActivation<{ query: string }>(),
		);
		const { open, close } = result.current;
		expect(result.current.activation).toBeUndefined();

		act(() => open({ query: "a" }));
		expect(result.current.activation).toEqual({ query: "a", revision: 1 });
		act(() => open({ query: "a" }));
		expect(result.current.activation).toEqual({ query: "a", revision: 2 });

		act(() => close());
		expect(result.current.activation).toBeUndefined();
		act(() => open({ query: "b" }));
		expect(result.current.activation).toEqual({ query: "b", revision: 3 });

		// The opener and closer stay the same across renders.
		expect(result.current.open).toBe(open);
		expect(result.current.close).toBe(close);
	});
});
