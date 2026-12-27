// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import type { DockviewPanelApi } from "dockview-react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePaneRenameControls } from "@/components/workspace/PaneRenameControls";
import { usePaneTitleOverrides } from "@/lib/workspace/pane/paneTitleOverrideStore";

describe("usePaneRenameControls", () => {
	beforeEach(() => {
		usePaneTitleOverrides.setState({ overrides: {} });
	});

	it("restores the fallback panel title when another window clears the override (#2690)", () => {
		const panel = {
			id: "term:1",
			title: "local · repo",
			setTitle: vi.fn((next: string) => {
				panel.title = next;
			}),
		};
		const api = panel as unknown as DockviewPanelApi;

		renderHook(() =>
			usePaneRenameControls({
				agent: undefined,
				api,
				automaticTitle: "local · repo",
			}),
		);

		act(() => {
			usePaneTitleOverrides
				.getState()
				.setOverride("term:1", "Deploy logs", "local · repo");
		});
		expect(panel.setTitle).toHaveBeenLastCalledWith("Deploy logs");
		expect(panel.title).toBe("Deploy logs");

		act(() => {
			usePaneTitleOverrides.getState().clearOverride("term:1");
		});
		expect(panel.setTitle).toHaveBeenLastCalledWith("local · repo");
		expect(panel.title).toBe("local · repo");
	});
});
