// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { KeepWhole } from "./KeepWhole";

afterEach(cleanup);

const whole = (container: HTMLElement) =>
	[...container.querySelectorAll(".whitespace-nowrap")].map(
		(part) => part.textContent,
	);

describe("KeepWhole", () => {
	it("keeps each mention of the name on one line and the text as it was", () => {
		const text =
			"Another Host has Build box 2's address, and the backend there isn't set up for Build box 2.";
		const { container } = render(<KeepWhole text={text} name="Build box 2" />);
		expect(container.textContent).toBe(text);
		expect(whole(container)).toEqual(["Build box 2", "Build box 2"]);
	});

	it("keeps each of several names, also where one begins with another", () => {
		const text = "build and build-box (a.b) are links";
		const { container } = render(
			<KeepWhole text={text} name={["build", "build-box", "(a.b)"]} />,
		);
		expect(container.textContent).toBe(text);
		expect(whole(container)).toEqual(["build", "build-box", "(a.b)"]);
	});

	it("keeps each unit on one line with room to wrap between units", () => {
		const text = "Resets in 3 days 4 hr";
		const { container } = render(<KeepWhole text={text} name={["3 days", "4 hr"]} />);
		expect(container.textContent).toBe(text);
		expect(whole(container)).toEqual(["3 days", "4 hr"]);
	});

	it("leaves text that doesn't name it, or names nothing, as it is", () => {
		for (const name of [undefined, "", "gpu"]) {
			const { container } = render(<KeepWhole text="Nothing there" name={name} />);
			expect(container.innerHTML).toBe("Nothing there");
			cleanup();
		}
	});
});
