// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SpacesPane } from "./SpacesPane";
import { useStore } from "@/store";
import { t } from "@/lib/i18n";
import type { Agent } from "@/types";

vi.mock("./useSpacesRowsState", async (original) => {
	const actual = await original<typeof import("./useSpacesRowsState")>();
	return {
		...actual,
		useOpenSpaceRowState: vi.fn(actual.useOpenSpaceRowState),
	};
});
import { useOpenSpaceRowState } from "./useSpacesRowsState";
import { usePaneTitleOverrides } from "@/lib/workspace/pane/paneTitleOverrideStore";

function agentPane(agentId: string) {
	return { contentComponent: "agent", params: { agentRef: { agentId } } };
}

function seedStore() {
	const spaces = [
		{ id: "desk-1", name: "Build" },
		{ id: "desk-2", name: "Review" },
	];
	useStore.setState({
		spaces,
		desktops: spaces,
		activeSpaceId: "desk-1",
		activeDesktopId: "desk-1",
		layouts: {
			"desk-1": {
				panels: {
					file: { contentComponent: "fileviewer", title: "README.md" },
				},
			},
			"desk-2": {
				panels: { web: { contentComponent: "browser", title: "Preview" } },
			},
		},
	});
}

describe("pane row renders", () => {
	afterEach(() => {
		cleanup();
		usePaneTitleOverrides.setState({ overrides: {} });
		useStore.setState({ layouts: {}, agents: [] });
	});
	it.each(["web", "other"])(
		"renders only a row whose title changed (%s)",
		(id) => {
			seedStore();
			render(<SpacesPane />);
			const renders = vi.mocked(useOpenSpaceRowState);
			renders.mockClear();
			act(() =>
				usePaneTitleOverrides.getState().setOverride(id, "Renamed", "Before"),
			);
			expect(renders.mock.calls.map(([row]) => row.panelId)).toEqual(
				id === "other" ? [] : [id],
			);
		},
	);

	it("offers End terminal for a new managed local shell but not its converted agent", async () => {
		seedStore();
		const binding = {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			sessionId: "shell",
			workspaceId: "dure-local-shells-v1",
		};
		useStore.setState({
			layouts: {
				"desk-1": {
					panels: {
						slot: {
							contentComponent: "terminal",
							params: { binding, sessionId: "shell" },
						},
					},
				},
			},
		});
		const { container } = render(<SpacesPane />);
		const menu = () =>
			fireEvent.contextMenu(
				container.querySelector('[data-space-key="slot"]')!,
			);
		menu();
		expect(
			await screen.findByRole("menuitem", {
				name: t("spaces.actions.endTerminal"),
			}),
		).toBeTruthy();
		act(() =>
			useStore.setState({
				agents: [
					{
						id: "agent-a",
						provider: "codex",
						sessionId: "shell",
						worktreePath: "/app",
						name: "Agent",
					} as Agent,
				],
			}),
		);
		await waitFor(() =>
			expect(
				screen.queryByRole("menuitem", {
					name: t("spaces.actions.endTerminal"),
				}),
			).toBeNull(),
		);
		expect(
			screen.getByRole("menuitem", { name: t("common.closePane") }),
		).toBeTruthy();
		act(() =>
			useStore.setState({
				layouts: { "desk-1": { panels: { slot: agentPane("agent-a") } } },
			}),
		);
		await waitFor(() =>
			expect(
				screen.queryByRole("menuitem", {
					name: t("spaces.actions.endTerminal"),
				}),
			).toBeNull(),
		);
		expect(
			screen.getByRole("menuitem", { name: t("common.closePane") }),
		).toBeTruthy();
	});
});
