// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { WorkSideFrame } from "@/components/work/WorkSideFrame";
import { useWorkSideStore } from "@/lib/work/workSideStore";

const key = "local\nexample";

afterEach(() => {
	cleanup();
	useWorkSideStore.getState().setWidth(key, undefined);
});

function show(room: number) {
	const host = document.body.appendChild(document.createElement("div"));
	Object.defineProperty(host, "clientWidth", { value: room });
	const close = vi.fn();
	render(<WorkSideFrame rowKey={key} onClose={close}>Preview</WorkSideFrame>, { container: host });
	return close;
}

describe("Work side divider", () => {
	it("moves in the direction of the arrow, protects the conversation and returns to automatic sizing", () => {
		const close = show(1200);
		const splitter = screen.getByRole("separator");
		const width = () => Number(splitter.getAttribute("aria-valuenow"));
		expect(width()).toBe(448);
		fireEvent.keyDown(splitter, { key: "ArrowLeft" });
		expect(width()).toBe(464);
		fireEvent.keyDown(splitter, { key: "ArrowRight" });
		expect(width()).toBe(448);
		fireEvent.keyDown(splitter, { key: "End" });
		expect(width()).toBe(840);
		fireEvent.keyDown(splitter, { key: "Home" });
		expect(width()).toBe(304);
		fireEvent.keyDown(splitter, { key: "Enter" });
		expect(width()).toBe(448);
		expect(useWorkSideStore.getState().widthByRow.has(key)).toBe(false);
		fireEvent.keyDown(splitter, { key: "Escape" });
		expect(close).toHaveBeenCalledOnce();
	});

	it("does not offer a divider without room or overwrite the choice made in a wider column", () => {
		useWorkSideStore.getState().setWidth(key, 710);
		show(660);
		expect(screen.queryByRole("separator")).toBeNull();
		expect(useWorkSideStore.getState().widthByRow.get(key)).toBe(710);
	});
});
