// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useDockedTerminalLift } from "./useDockedTerminalLift";

const ROW = 18;
let visible = 300;
const terminalWheel = vi.fn();

/** A grid of `lines` in a pane that is `visible` high. */
function Terminal({ docked, lines }: { docked: boolean; lines: string[] }) {
	const surface = useRef<HTMLDivElement>(null);
	const grid = useRef<HTMLDivElement>(null);
	useDockedTerminalLift(surface, grid, docked);
	return (
		<div ref={surface} data-testid="surface">
			<div ref={grid} onWheel={terminalWheel}>
				{lines.map((line, index) => (
					// biome-ignore lint/suspicious/noArrayIndexKey: a row is its place
					<div key={index} className="terminal-viewport-row">
						{line}
					</div>
				))}
			</div>
		</div>
	);
}

beforeEach(() => {
	visible = 300;
	terminalWheel.mockClear();
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(ROW);
	vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(
		() => visible,
	);
	vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(
		function (this: HTMLElement) {
			return [...(this.parentElement?.children ?? [])].indexOf(this) * ROW;
		},
	);
});
afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

const full = Array.from({ length: 20 }, (_, index) => `line ${index}`);
const short = ["$ claude", "API Error 401", "exited", ...Array(17).fill("")];
const lift = (view: ReturnType<typeof render>) =>
	view.getByTestId("surface").style.getPropertyValue("--terminal-lift");

it("raises a full screen above the message and leaves short output in view", () => {
	// 20 rows of 18 px in the 300 px that the message leaves.
	expect(lift(render(<Terminal docked lines={full} />))).toBe("60px");
	cleanup();
	expect(lift(render(<Terminal docked lines={short} />))).toBe("0px");
});

it("shows the hidden rows first, then leaves the wheel to the terminal", () => {
	const view = render(<Terminal docked lines={full} />);
	const row = view.getByText("line 0");
	const up = () => fireEvent.wheel(row, { deltaY: -54 });
	expect(up()).toBe(false);
	expect(lift(view)).toBe("6px");
	up();
	expect(lift(view)).toBe("0px");
	expect(terminalWheel).not.toHaveBeenCalled();
	up();
	expect(terminalWheel).toHaveBeenCalledOnce();
});

it("follows a live session that prints on", async () => {
	const view = render(<Terminal docked lines={short} />);
	view.rerender(<Terminal docked lines={full} />);
	await vi.waitFor(() => expect(lift(view)).toBe("60px"));
});

it("leaves nothing behind once the message has gone", () => {
	const view = render(<Terminal docked lines={full} />);
	view.rerender(<Terminal docked={false} lines={full} />);
	expect(view.getByTestId("surface").getAttribute("style")).toBeFalsy();
	fireEvent.wheel(view.getByText("line 0"), { deltaY: -54 });
	expect(terminalWheel).toHaveBeenCalledOnce();
});
