// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useDockedTerminalLift } from "./useDockedTerminalLift";

const ROW = 18;
let visible = 300;
const terminalWheel = vi.fn();

const raised = (root: Document) =>
	-Number.parseFloat(
		root
			.querySelector<HTMLElement>("[data-testid=surface]")
			?.style.getPropertyValue("--terminal-raised")
			.split(" ")[1] ?? "0",
	) || 0;

/** A grid of `lines` in a pane that is `visible` high. */
function Terminal({
	docked,
	lines,
	followsTail = true,
}: {
	docked: boolean;
	lines: string[];
	followsTail?: boolean;
}) {
	const surface = useRef<HTMLDivElement>(null);
	const grid = useRef<HTMLDivElement>(null);
	useDockedTerminalLift(surface, grid, docked);
	return (
		<div ref={surface} data-testid="surface">
			<div ref={grid} onWheel={terminalWheel}>
				<div data-terminal-follows-tail={followsTail}>
					{lines.map((line, index) => (
						<div key={index} className="terminal-viewport-row">
							{line}
						</div>
					))}
				</div>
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
	// Rows where they stand in a grid whose text is raised as the surface says.
	vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
		function (this: HTMLElement) {
			if (!this.classList.contains("terminal-viewport-row"))
				return new DOMRect(0, 0, 560, 360);
			const index = [...(this.parentElement?.children ?? [])].indexOf(this);
			return new DOMRect(0, index * ROW - raised(this.ownerDocument), 560, ROW);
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
	view.getByTestId("surface").style.getPropertyValue("--terminal-raised");

it("raises a full screen above the message and leaves short output in view", () => {
	// 20 rows of 18 px in the 300 px that the message leaves.
	expect(lift(render(<Terminal docked lines={full} />))).toBe("0 -60px");
	cleanup();
	expect(lift(render(<Terminal docked lines={short} />))).toBe("none");
});

it("shows the hidden rows first, then leaves the wheel to the terminal", () => {
	const view = render(<Terminal docked lines={full} />);
	const row = view.getByText("line 0");
	const up = () => fireEvent.wheel(row, { deltaY: -54 });
	expect(up()).toBe(false);
	expect(lift(view)).toBe("0 -6px");
	up();
	expect(lift(view)).toBe("none");
	expect(terminalWheel).not.toHaveBeenCalled();
	up();
	expect(terminalWheel).toHaveBeenCalledOnce();
});

it("follows a live session that prints on", async () => {
	const view = render(<Terminal docked lines={short} />);
	view.rerender(<Terminal docked lines={full} />);
	await vi.waitFor(() => expect(lift(view)).toBe("0 -60px"));
});

it("leaves a sideways turn to a grid wider than the pane", () => {
	const view = render(<Terminal docked lines={full} />);
	fireEvent.wheel(view.getByText("line 0"), { deltaX: 40, deltaY: -2 });
	expect(lift(view)).toBe("0 -60px");
	expect(terminalWheel).toHaveBeenCalledOnce();
});

it("shows the end again when a person types or is back at the end of the history", async () => {
	const view = render(<Terminal docked lines={full} />);
	const row = view.getByText("line 0");
	const up = () => fireEvent.wheel(row, { deltaY: -90 });
	up();
	fireEvent.keyDown(row, { key: "c", metaKey: true });
	fireEvent.keyDown(row, { key: "Shift" });
	expect(lift(view)).toBe("none");
	fireEvent.keyDown(row, { key: "y" });
	expect(lift(view)).toBe("0 -60px");

	up();
	view.rerender(<Terminal docked lines={full} followsTail={false} />);
	await new Promise((resolve) => requestAnimationFrame(resolve));
	expect(lift(view)).toBe("none");
	// The jump button, for one, brings the Host back to the end.
	view.rerender(<Terminal docked lines={full} />);
	await vi.waitFor(() => expect(lift(view)).toBe("0 -60px"));
});

it("leaves nothing behind once the message has gone", () => {
	const view = render(<Terminal docked lines={full} />);
	view.rerender(<Terminal docked={false} lines={full} />);
	expect(view.getByTestId("surface").getAttribute("style")).toBeFalsy();
	fireEvent.wheel(view.getByText("line 0"), { deltaY: -54 });
	expect(terminalWheel).toHaveBeenCalledOnce();
});
