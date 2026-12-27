// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { UncutText } from "./UncutText";

afterEach(cleanup);

it("keeps each part in one piece and the text as it was", () => {
	const text = "Dure chose “21 hr”: resets in 21 hr.";
	const { container } = render(<UncutText text={text} whole={["21 hr", "gone", "21 hr"]} />);
	expect(container.textContent).toBe(text);
	expect([...container.querySelectorAll("span")].map((part) => part.textContent)).toEqual(["21 hr", "21 hr"]);
});
