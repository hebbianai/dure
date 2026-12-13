// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { SpacesRowInfoLine } from "@/components/spaces/SpacesRowInfoLine";

afterEach(cleanup);

it("reads as one line with only the pasteable parts in mono", () => {
	const { container } = render(
		<SpacesRowInfoLine
			parts={[
				{ text: "Release" },
				{ text: "agent/changelog", mono: true },
				{ text: "Check the changelog links." },
			]}
		/>,
	);
	expect(container.textContent).toBe(
		"Release · agent/changelog · Check the changelog links.",
	);
	expect(
		[...container.querySelectorAll(".font-mono")].map((node) => node.textContent),
	).toEqual(["agent/changelog"]);
});
