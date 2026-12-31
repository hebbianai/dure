// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import {
	type DockviewApi,
	DockviewReact,
	type IDockviewPanelProps,
} from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { useShownToPerson } from "./PaneShownContext";
import { activateOnPointerDown } from "./WorkspacePaneContent";

vi.mock("@/components/Toaster", () => ({
	BriefToasts: ({ paneId }: { paneId?: string }) => <i data-toasts={paneId} />,
}));

afterEach(cleanup);

function Content({ id, shown }: { id: string; shown: Map<string, boolean> }) {
	shown.set(id, useShownToPerson());
	return null;
}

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

	it("tells what is in a pane when its tab is hidden behind another", () => {
		const shown = new Map<string, boolean>();
		const Pane = activateOnPointerDown(({ api }: IDockviewPanelProps) => <Content id={api.id} shown={shown} />);
		let dock!: DockviewApi;
		render(
			<DockviewReact
				components={{ pane: Pane }}
				onReady={({ api }) => {
					dock = api;
				}}
			/>,
		);
		act(() => {
			dock.layout(800, 600);
			dock.addPanel({ id: "first", component: "pane" });
		});
		expect(shown.get("first")).toBe(true);
		act(() => {
			dock.addPanel({ id: "second", component: "pane", position: { referencePanel: "first", direction: "within" } });
		});
		expect([shown.get("first"), shown.get("second")]).toEqual([false, true]);
		act(() => dock.getPanel("first")?.api.setActive());
		expect([shown.get("first"), shown.get("second")]).toEqual([true, false]);
	});

	it("leaves the toasts of a pane too narrow to show one whole to the workspace column, until the pane is wide again", () => {
		const Pane = activateOnPointerDown(({ api }: IDockviewPanelProps) => (
			<p>{api.id}</p>
		));
		let dock!: DockviewApi;
		const { container } = render(
			<DockviewReact
				components={{ pane: Pane }}
				onReady={({ api }) => {
					dock = api;
				}}
			/>,
		);
		const columns = () =>
			[...container.querySelectorAll("[data-toasts]")]
				.map((column) => column.getAttribute("data-toasts"))
				.sort();
		act(() => {
			dock.layout(800, 600);
			dock.addPanel({ id: "left", component: "pane" });
			dock.addPanel({
				id: "right",
				component: "pane",
				position: { referencePanel: "left", direction: "right" },
			});
		});
		expect(columns()).toEqual(["left", "right"]);

		act(() => dock.getPanel("left")?.group.api.setSize({ width: 120 }));
		expect(dock.getPanel("left")?.api.width).toBe(120);
		expect(columns()).toEqual(["right"]);

		act(() => dock.getPanel("left")?.group.api.setSize({ width: 400 }));
		expect(columns()).toEqual(["left", "right"]);
	});
});
