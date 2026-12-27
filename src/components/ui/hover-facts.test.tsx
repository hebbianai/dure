// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { HoverFacts } from "@/components/ui/hover-facts";

afterEach(cleanup);

it("puts a group's name over its rows and marks a share that is used up", () => {
	const { container } = render(
		<HoverFacts
			heading={["Provider", "work"]}
			groups={[
				{
					name: "Group",
					facts: [
						{
							id: "week",
							label: "Weekly",
							detail: "in 1 day",
							value: "100% used",
							share: { pct: 120, reached: true },
						},
					],
				},
				{ facts: [{ id: "note", label: "No reading" }] },
			]}
		/>,
	);
	const groups = container.querySelectorAll("[data-slot='hover-facts-group']");
	expect(groups).toHaveLength(2);
	expect(groups[0].firstElementChild?.textContent).toBe("Group");
	const share = groups[0].querySelector<HTMLElement>(
		"[data-slot='hover-fact-share']",
	);
	expect(share?.style.width).toBe("100%");
	expect(share?.dataset.reached).toBe("true");
	expect(groups[1].textContent).toBe("No reading");
	expect(groups[1].querySelector("[data-slot='hover-fact-share']")).toBeNull();
});
