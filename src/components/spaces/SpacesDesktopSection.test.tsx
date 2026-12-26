// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SpacesDesktopSection } from "@/components/spaces/SpacesDesktopSection";
import type { SpacesGroupLevel } from "@/components/spaces/SpacesGroupHeader";
import type { Desktop } from "@/types";

afterEach(() => {
	cleanup();
});

function section(desktop: Desktop, level: SpacesGroupLevel) {
	const { container } = render(
		<SpacesDesktopSection
			desktop={desktop}
			level={level}
			sectionKey={desktop.id}
			attentionCount={0}
			canClose
			isDropTarget={false}
			onActivate={vi.fn()}
			onAddAgent={vi.fn()}
			onAddTerminal={vi.fn()}
			onDragEnterSection={vi.fn()}
			onDragLeaveSection={vi.fn()}
			onDropOnDesktop={vi.fn()}
		>
			<div />
		</SpacesDesktopSection>,
	);
	const element = container.querySelector(
		`[data-space-desktop-section="${desktop.id}"]`,
	);
	if (!element) throw new Error("the section was not drawn");
	return element;
}

describe("SpacesDesktopSection", () => {
	// A step of its own made its rows narrower than every other Space's, and
	// they alone moved their time to a second line at the list's default width.
	it.each(["group", "sub"] as const)(
		"puts a Space that is in its own window on the columns of any other Space at the %s level",
		(level) => {
			const plain = section({ id: "main", name: "Main" }, level);
			const held = section(
				{ id: "held", name: "chat-a", kind: "popout", originSpaceId: "main" },
				level,
			);
			expect(held.className).toBe(plain.className);
		},
	);
});
