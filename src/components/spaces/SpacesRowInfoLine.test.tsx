// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { SpacesRowInfoLine } from "@/components/spaces/SpacesRowInfoLine";

afterEach(cleanup);

it("wraps at field boundaries with only the pasteable parts in mono", () => {
	const { container } = render(
		<SpacesRowInfoLine
			parts={[
				{ text: "Release" },
				{ text: "agent/changelog", mono: true },
				{ text: "build-runner-eu-central-1.example.com" },
			]}
		/>,
	);
	const fields = container.querySelector('[data-slot="space-row-info"]');
	expect([...fields!.children].map((field) => field.textContent)).toEqual([
		"Release",
		"agent/changelog",
		"build-runner-eu-central-1.example.com",
	]);
	expect(
		[...container.querySelectorAll(".font-mono")].map((node) => node.textContent),
	).toEqual(["agent/changelog"]);
});
