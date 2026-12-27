// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { IconButton } from "@/components/ui/icon-button";
import { UsageMeterPopover } from "@/components/usage/UsageMeterPopover";
import { pressKey, pressPointer } from "@/test/keyboardFocus";

function open() {
	render(
		<UsageMeterPopover provider="codex" pct={46} tip="Codex usage">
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

	it("opened from the keyboard, focuses its first control", () => {
		pressKey(document, "Enter");
		open();

		expect(document.activeElement).toBe(
			screen.getByRole("button", { name: "Refresh usage" }),
		);
	});

	it("renders partial pool exhaustion in warning tone below 60% and keeps the amber ring visible at 0%", () => {
		const { container, rerender } = render(
			<UsageMeterPopover
				provider="antigravity"
				pct={52}
				partialLimitReached
				tip="Antigravity usage"
			>
				<div />
			</UsageMeterPopover>,
		);
		const ring = container.querySelector<HTMLElement>(
			'[data-slot="usage-meter-ring"]',
		);
		expect(ring?.dataset.level).toBe("warning");
		expect(ring?.dataset.pct).toBe("52");
		expect(ring?.dataset.partialLimit).toBe("true");
		expect(
			container
				.querySelector('[data-slot="usage-meter-ring-track"]')
				?.getAttribute("class"),
		).toContain("stroke-status-warn/35");
		expect(
			container
				.querySelector('[data-slot="usage-meter-ring-value"]')
				?.getAttribute("stroke"),
		).toBe("var(--status-warn)");
		const label = container.querySelector('[data-slot="usage-meter-label"]');
		expect(label?.textContent).toBe("52%");
		expect(label?.className).toContain("text-status-warn");

		rerender(
			<UsageMeterPopover
				provider="antigravity"
				pct={0}
				partialLimitReached
				tip="Antigravity usage"
			>
				<div />
			</UsageMeterPopover>,
		);
		expect(ring?.dataset.level).toBe("warning");
		expect(ring?.dataset.pct).toBe("0");
		expect(
			container
				.querySelector('[data-slot="usage-meter-ring-track"]')
				?.getAttribute("class"),
		).toContain("stroke-status-warn/50");
		expect(
			container.querySelector('[data-slot="usage-meter-ring-value"]'),
		).toBeNull();
		expect(
			container.querySelector('[data-slot="usage-meter-label"]')?.textContent,
		).toBe("0%");
	});
});
