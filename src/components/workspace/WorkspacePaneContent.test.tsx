// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { activateOnPointerDown } from "./WorkspacePaneContent";

vi.mock("@/components/Toaster", () => ({ BriefToasts: () => null }));

afterEach(cleanup);

/** A pane's panel api whose group a test makes active. */
function paneApi(id: string, active: boolean) {
	const listeners = new Set<() => void>();
	const api = {
		id,
		isVisible: true,
		isActive: active,
		isGroupActive: active,
		onDidVisibilityChange: () => ({ dispose() {} }),
		onDidActiveGroupChange: (listener: () => void) => {
			listeners.add(listener);
			return { dispose: () => listeners.delete(listener) };
		},
	};
	return {
		props: { api } as unknown as IDockviewPanelProps,
		setActive(next: boolean) {
			api.isGroupActive = next;
			for (const listener of listeners) listener();
		},
	};
}

describe("activateOnPointerDown", () => {
	it("moves the working line's light only in the pane in focus", () => {
		const rendered = vi.fn();
		const Pane = activateOnPointerDown(({ api }: IDockviewPanelProps) => {
			rendered(api.id);
			return <TextShimmer>{api.id}</TextShimmer>;
		});
		const left = paneApi("left", true);
		const right = paneApi("right", false);
		const { container } = render(
			<>
				<Pane {...left.props} />
				<Pane {...right.props} />
			</>,
		);
		const lit = () =>
			[...container.querySelectorAll(".chat-shimmer-light")].map(
				(light) => light.parentElement?.textContent,
			);
		expect(lit()).toEqual(["left"]);
		rendered.mockClear();

		act(() => {
			left.setActive(false);
			right.setActive(true);
		});
		expect(lit()).toEqual(["right"]);
		// Both lines still read as live, and no pane was drawn again for it.
		expect(container.querySelectorAll(".chat-shimmer")).toHaveLength(2);
		expect(rendered).not.toHaveBeenCalled();
	});
});
