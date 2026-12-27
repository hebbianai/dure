// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SpacesDesktopSection } from "@/components/spaces/SpacesDesktopSection";
import type { Desktop } from "@/types";

afterEach(() => {
	cleanup();
});

function section(desktop: Desktop) {
	const { container } = render(
		<SpacesDesktopSection
			desktop={desktop}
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
	it("aligns a separate window with the other Spaces", () => {
		const plain = section({ id: "main", name: "Main" });
		const held = section({ id: "held", name: "chat-a", kind: "popout", originSpaceId: "main" });
		expect(held.className).toBe(plain.className);
	});
});
