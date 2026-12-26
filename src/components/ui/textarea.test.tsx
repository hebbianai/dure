// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { Textarea } from "@/components/ui/textarea";
import { hasUnsentText } from "@/lib/ui/unsentText";

afterEach(cleanup);

const box = (value: string) => <Textarea value={value} onChange={() => {}} />;
const write = (value: string) =>
	fireEvent.change(screen.getByRole("textbox"), { target: { value } });

it("says that it holds what the person wrote until it is sent or closed, but not a text it opened with (#4105)", () => {
	const { rerender, unmount } = render(box("a saved prompt"));
	expect(hasUnsentText()).toBe(false);

	write("a saved prompt, changed");
	rerender(box("a saved prompt, changed"));
	expect(hasUnsentText()).toBe(true);
	rerender(box(""));
	expect(hasUnsentText()).toBe(false);

	write("more");
	rerender(box("more"));
	expect(hasUnsentText()).toBe(true);
	unmount();
	expect(hasUnsentText()).toBe(false);
});
