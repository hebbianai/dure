// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { IconButton } from "@/components/ui/icon-button";
import { UsageMeterPopover } from "@/components/usage/UsageMeterPopover";
import type { UsageHover } from "@/lib/usage/usageHover";
import { pressKey, pressPointer } from "@/test/keyboardFocus";
import { hoverHint } from "@/test/tooltip";

const hover: UsageHover = {
	heading: "Codex · work",
	groups: [
		{
			facts: [
				{
					id: "5h",
					label: "5-hour limit",
					detail: "in 2 hr",
					value: "46% used",
					share: { pct: 46, reached: false },
				},
			],
		},
	],
	spoken: ["5-hour limit, 46% used", "Weekly, 12% used"],
};

function open() {
	render(
		<UsageMeterPopover provider="codex" pct={46} hover={hover}>
			<IconButton title="Refresh usage" />
		</UsageMeterPopover>,
	);
	fireEvent.click(screen.getByRole("button"));
	return screen.getByRole("dialog");
}

describe("UsageMeterPopover", () => {
	afterEach(() => {
		cleanup();
		pressKey();
	});

	it("opened by a click, takes focus itself instead of lighting up its refresh button", () => {
		pressPointer();
		const popover = open();

		expect(document.activeElement).toBe(popover);
		expect(screen.queryByRole("tooltip")).toBeNull();
	});

	it("shows the limits as rows on hover and says one sentence for each to a screen reader", async () => {
		render(
			<UsageMeterPopover provider="codex" pct={46} hover={hover}>
				{null}
			</UsageMeterPopover>,
		);
		const ring = screen.getByRole("button");
		const described = document.getElementById(
			ring.getAttribute("aria-describedby") ?? "",
		);
		expect([...(described?.children ?? [])].map((e) => e.textContent)).toEqual([
			"5-hour limit, 46% used. ",
			"Weekly, 12% used. ",
		]);

		await hoverHint(ring);
		const bubble = document.querySelector("[data-slot='tooltip-content']");
		expect(
			bubble?.querySelector("[data-slot='hover-facts-heading']")?.textContent,
		).toBe("Codex · work");
		expect(
			bubble?.querySelector<HTMLElement>("[data-slot='hover-fact-share']")
				?.style.width,
		).toBe("46%");
		expect(bubble?.querySelector("button, a, [tabindex]")).toBeNull();
	});

	it("opened from the keyboard, focuses its first control", () => {
		pressKey(document, "Enter");
		open();

		expect(document.activeElement).toBe(
			screen.getByRole("button", { name: "Refresh usage" }),
		);
	});
});
