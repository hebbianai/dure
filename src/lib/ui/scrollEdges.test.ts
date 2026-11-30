import { describe, expect, it } from "vitest";
import { scrollEdges } from "@/lib/ui/scrollEdges";

describe("scrollEdges", () => {
	it("hides nothing while the content fits its window", () => {
		expect(
			scrollEdges({ scrollTop: 0, clientHeight: 200, scrollHeight: 200 }),
		).toEqual({ above: false, below: false });
		// Rounded heights a pixel apart still fit.
		expect(
			scrollEdges({ scrollTop: 0, clientHeight: 200, scrollHeight: 201 }),
		).toEqual({ above: false, below: false });
	});

	it("says more follows below a capped list at its top", () => {
		expect(
			scrollEdges({ scrollTop: 0, clientHeight: 200, scrollHeight: 322 }),
		).toEqual({ above: false, below: true });
	});

	it("says both ends hide rows part way down", () => {
		expect(
			scrollEdges({ scrollTop: 60.5, clientHeight: 200, scrollHeight: 322 }),
		).toEqual({ above: true, below: true });
	});

	it("says only rows above are hidden at the end", () => {
		expect(
			scrollEdges({ scrollTop: 122, clientHeight: 200, scrollHeight: 322 }),
		).toEqual({ above: true, below: false });
		// A fractional scroll position at the end is still the end.
		expect(
			scrollEdges({ scrollTop: 121.5, clientHeight: 200, scrollHeight: 322 }),
		).toEqual({ above: true, below: false });
	});
});
