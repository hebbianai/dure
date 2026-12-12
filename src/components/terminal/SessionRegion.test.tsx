// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import {
	DockedSessionMessage,
	SessionRegion,
	useSessionDockTaken,
} from "./SessionRegion";

afterEach(cleanup);

const regions = (container: HTMLElement) =>
	container.querySelectorAll('[data-slot="session-region"]');
const dockOf = (container: HTMLElement) => regions(container)[0]?.lastElementChild;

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
	expect(regions(view.container)).toHaveLength(1);
	const message = screen.getByText("ended");
	expect(dockOf(view.container)?.contains(message)).toBe(true);
	expect(message.closest("[inert]")).toBeNull();
});

function Taken() {
	return <output>{String(useSessionDockTaken())}</output>;
}

it("stays taken until the last message has gone", () => {
	const region = (first: boolean, second: boolean) => (
		<SessionRegion>
			<Taken />
			{first && <DockedSessionMessage key="a">one</DockedSessionMessage>}
			{second && <DockedSessionMessage key="b">two</DockedSessionMessage>}
		</SessionRegion>
	);
	const view = render(region(true, true));
	const taken = () => screen.getByRole("status").textContent;
	expect(taken()).toBe("true");
	view.rerender(region(false, true));
	expect(taken()).toBe("true");
	view.rerender(region(false, false));
	expect(taken()).toBe("false");
	expect(dockOf(view.container)?.childElementCount).toBe(0);
});
