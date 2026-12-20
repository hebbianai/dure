// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { SpacesRowInfoLine } from "@/components/spaces/SpacesRowInfoLine";
import { t } from "@/lib/i18n";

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

it("leads with the computer, outside the text its width cuts off", () => {
	const computer = "build-runner-eu-central-1.example.com";
	const on = t("agents.row.runsOn", { location: computer });
	const cut = '[data-slot="overflow-reveal-text"]';
	const { container, rerender } = render(
		<SpacesRowInfoLine
			computer={computer}
			parts={[{ text: "agent/changelog", mono: true }]}
		/>,
	);
	expect(container.textContent).toBe(`${on} · agent/changelog`);
	expect(container.querySelector(cut)?.textContent).toBe("agent/changelog");
	expect(container.querySelector(".font-mono")?.textContent).toBe(
		"agent/changelog",
	);

	rerender(<SpacesRowInfoLine computer={computer} parts={[]} />);
	expect(container.textContent).toBe(on);
	expect(container.querySelector(cut)).toBeNull();
});
