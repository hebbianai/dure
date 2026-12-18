// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import {
	type DockviewApi,
	DockviewReact,
	type IDockviewPanelProps,
} from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { activateOnPointerDown } from "./WorkspacePaneContent";

vi.mock("@/components/Toaster", () => ({ BriefToasts: () => null }));

afterEach(cleanup);

describe("activateOnPointerDown", () => {
	it("moves the working line's light only in the pane in focus", () => {
		const rendered = vi.fn();
		const Pane = activateOnPointerDown(({ api }: IDockviewPanelProps) => {
			rendered(api.id);
			return <TextShimmer>{api.id}</TextShimmer>;
		});
		let dock!: DockviewApi;
		const { container } = render(
			<DockviewReact
				components={{ pane: Pane }}
				onReady={({ api }) => {
					dock = api;
				}}
			/>,
		);
		const add = (id: string, beside?: string, direction = "right") =>
			dock.addPanel({
				id,
				component: "pane",
				position: beside
					? { referencePanel: beside, direction: direction as "right" }
					: undefined,
			});
		const lit = () =>
			[...container.querySelectorAll(".chat-shimmer-light")].map(
				(light) => light.parentElement?.textContent,
			);
		act(() => {
			dock.layout(800, 600);
			add("left");
			add("right", "left");
		});
		expect(lit()).toEqual(["right"]);
		rendered.mockClear();
		act(() => dock.getPanel("left")?.group.api.setActive());
		expect(lit()).toEqual(["left"]);
		// Both lines still read as live, and no pane was drawn again for it.
		expect(container.querySelectorAll(".chat-shimmer")).toHaveLength(2);
		expect(rendered).not.toHaveBeenCalled();

		// "Replace with agent" in the pane in focus, then a press on the other.
		act(() => {
			add("new", "left", "within");
			const old = dock.getPanel("left");
			if (old) dock.removePanel(old);
		});
		expect(lit()).toEqual(["new"]);
		act(() => dock.getPanel("right")?.group.api.setActive());
		expect(lit()).toEqual(["right"]);
	});
});
