// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ResizablePanel } from "@/components/ui/resizable-panel";

afterEach(cleanup);

describe("panel divider", () => {
	it.each(["left", "right"] as const)("drags the %s panel by the pointer delta, committing only on release", (side) => {
		const save = vi.fn();
		render(
			<ResizablePanel
				side={side}
				label="Preview"
				preferred={264}
				layout={() => ({ min: 160, max: 420, initial: 220 })}
				onWidth={save}
			/>,
		);
		const divider = screen.getByRole("separator");
		divider.setPointerCapture = vi.fn();
		const pointer = (clientX: number) => ({ clientX, pointerId: 1, isPrimary: true, button: 0 });
		fireEvent.pointerDown(divider, pointer(739));
		fireEvent.pointerMove(divider, pointer(715));
		const width = side === "left" ? 240 : 288;
		expect(divider.getAttribute("aria-valuenow")).toBe(String(width));
		expect(save).not.toHaveBeenCalled();
		fireEvent.pointerUp(divider, pointer(715));
		expect(save).toHaveBeenCalledExactlyOnceWith(width);

		fireEvent.pointerDown(divider, pointer(739));
		fireEvent.pointerMove(divider, pointer(800));
		const escapeKey = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
		escapeKey.preventDefault();
		fireEvent(divider, escapeKey);
		fireEvent.pointerUp(divider, pointer(800));
		expect(save).toHaveBeenCalledTimes(1);
		fireEvent.doubleClick(divider);
		expect(save).toHaveBeenLastCalledWith(undefined);
	});
});
