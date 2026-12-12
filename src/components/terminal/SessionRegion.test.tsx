// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { DockedSessionMessage, SessionRegion } from "./SessionRegion";

afterEach(cleanup);

const dockOf = (container: HTMLElement) =>
	container.querySelector(".group\\/session")?.lastElementChild;

it("docks a message from anywhere in its session below all of it", () => {
	const view = render(
		<SessionRegion>
			<div inert>
				<SessionRegion>
					<p>terminal</p>
					<DockedSessionMessage>ended</DockedSessionMessage>
				</SessionRegion>
			</div>
		</SessionRegion>,
	);
	// The terminal's own region is only content in the pane's: one dock, and
	// what covers or blocks the terminal does not reach the message.
	expect(view.container.querySelectorAll(".group\\/session")).toHaveLength(1);
	const message = screen.getByText("ended");
	expect(dockOf(view.container)?.contains(message)).toBe(true);
	expect(message.closest("[inert]")).toBeNull();
});

it("stays taken until the last message has gone", () => {
	const region = (first: boolean, second: boolean) => (
		<SessionRegion>
			{first && <DockedSessionMessage key="a">one</DockedSessionMessage>}
			{second && <DockedSessionMessage key="b">two</DockedSessionMessage>}
		</SessionRegion>
	);
	const view = render(region(true, true));
	const docked = () =>
		view.container.querySelector(".group\\/session")?.hasAttribute("data-docked");
	expect(docked()).toBe(true);
	view.rerender(region(false, true));
	expect(docked()).toBe(true);
	view.rerender(region(false, false));
	expect(docked()).toBe(false);
	expect(dockOf(view.container)?.childElementCount).toBe(0);
});
