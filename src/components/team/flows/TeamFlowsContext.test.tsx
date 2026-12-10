// @vitest-environment jsdom
import { render } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
	TeamFlowsProvider,
	useFollowWaiting,
} from "@/components/team/flows/TeamFlowsContext";
import type {
	TeamFlowsActions,
	TeamFlowsSnapshot,
	TeamFlowsSource,
} from "@/lib/team/flows/flowsModel";

function Showing({ organization }: { organization?: string }) {
	useFollowWaiting(organization);
	return null;
}

const shown = (source: TeamFlowsSource, organization?: string) => (
	<TeamFlowsProvider source={source}>
		<Showing organization={organization} />
	</TeamFlowsProvider>
);

describe("useFollowWaiting", () => {
	it("follows who waits from when a screen shows a workspace until it hides it or shows another", () => {
		const stops = new Map<string, () => void>();
		const followWaiting = vi.fn((organization: string) => {
			const stop = vi.fn();
			stops.set(organization, stop);
			return stop;
		});
		const source: TeamFlowsSource = {
			snapshot: {} as TeamFlowsSnapshot,
			actions: {} as TeamFlowsActions,
			followWaiting,
		};
		const { rerender, unmount } = render(shown(source, "org-a"));
		expect(followWaiting).toHaveBeenCalledWith("org-a");

		rerender(shown(source, "org-b"));
		expect(stops.get("org-a")).toHaveBeenCalledOnce();
		expect(followWaiting).toHaveBeenLastCalledWith("org-b");

		rerender(shown(source));
		expect(stops.get("org-b")).toHaveBeenCalledOnce();
		expect(followWaiting).toHaveBeenCalledTimes(2);

		rerender(shown(source, "org-c"));
		unmount();
		expect(stops.get("org-c")).toHaveBeenCalledOnce();
	});

	it("asks nothing of a source with no host to ask", () => {
		const source = {
			snapshot: {} as TeamFlowsSnapshot,
			actions: {} as TeamFlowsActions,
		};
		expect(() => render(shown(source, "org-a")).unmount()).not.toThrow();
	});
});
