// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import type { DurePluginViewContainer } from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";

vi.mock("@/components/plugins/IssueTrackerView", () => ({
	IssueTrackerView: ({ viewId }: { viewId: string }) => <div>Issue list: {viewId}</div>,
}));

import { PluginViewHost } from "@/components/plugins/PluginViewHost";

const trackerContainer = {
	plugin: {
		manifest: {
			schema_version: 2,
			id: "example.tracker",
			publisher: "example",
			version: "0.1.0",
			display_name: "Tracker",
			host_api: { min_inclusive: 1, max_inclusive: 2 },
			agent_integrations: [],
		},
		compatibility: {
			status: "supported",
			negotiated_host_api_version: 2,
			contributions: [{ id: "example.tracker.issue-tracker", family: "dure.issue-tracker", family_api_version: 1, placement: "workspace" }],
			ignored_optional_contributions: [],
			enabled_agent_integrations: [],
			ignored_optional_agent_integrations: [],
		},
		distribution: "bundled",
		installed: true,
		removable: false,
		settings_contribution: null,
		issue_tracker_contributions: [
			{
				contribution_id: "example.tracker.issue-tracker",
				provider: {
					schema_version: 1,
					provider: "tracker",
					operations: ["list", "show"],
				},
			},
		],
		view_contributions: [],
	},
	contributionId: "example.tracker.views",
	container: {
		id: "example.tracker.issues",
		location: "primary_sidebar",
		title: { default: "Tracker" },
		icon: "issues",
	},
	views: [
		{
			id: "example.tracker.issues.list",
			container_id: "example.tracker.issues",
			title: { default: "Issues" },
			kind: "issue_tracker",
			provider_contribution_id: "example.tracker.issue-tracker",
			default_query: "list",
		},
	],
} as unknown as DurePluginViewContainer;

describe("PluginViewHost", () => {
	beforeEach(() => {
		useWindowSidebarStore.setState({ pluginSelection: null });
		setLang("en");
		useStore.setState({
			language: "en",
			activeSpaceId: "space-1",
		});
	});

	afterEach(() => {
		cleanup();
		vi.clearAllMocks();
		setLang("ko");
	});

	it("renders a dure.github container through the generic plugin host without a dedicated GitHub workspace button", () => {
		const githubContribution: DurePluginViewContainer = {
			...trackerContainer,
			plugin: {
				...trackerContainer.plugin,
				manifest: { ...trackerContainer.plugin.manifest, id: "dure.github", display_name: "GitHub" },
			},
			container: { ...trackerContainer.container, title: { default: "GitHub" } },
		};
		render(<PluginViewHost contribution={githubContribution} />);
		expect(screen.getByText(`Issue list: ${trackerContainer.views[0].id}`)).toBeTruthy();
		expect(screen.queryByRole("button", { name: "Open GitHub workspace" })).toBeNull();
	});

	it("shows the provider-unavailable fallback when a container has no matching provider", () => {
		const emptyContribution: DurePluginViewContainer = {
			...trackerContainer,
			plugin: {
				...trackerContainer.plugin,
				issue_tracker_contributions: [],
			},
		};
		render(<PluginViewHost contribution={emptyContribution} />);
		expect(screen.queryByText(/Issue list:/)).toBeNull();
		expect(screen.getByRole("alert")).toBeTruthy();
	});

	it("follows external view navigation and retires a removed view without resurrecting it", () => {
		const contribution: DurePluginViewContainer = {
			...trackerContainer,
			views: [trackerContainer.views[0], { ...trackerContainer.views[0], id: "pane-claims", title: { default: "Claims" } }],
		};
		const { rerender } = render(<PluginViewHost contribution={contribution} />);
		act(() => useWindowSidebarStore.getState().openPluginView({ containerKey: pluginSidebarContainerKey(contribution), viewId: "pane-claims" }));
		expect(screen.getByText("Issue list: pane-claims")).toBeTruthy();
		rerender(<PluginViewHost contribution={{ ...contribution, views: [contribution.views[0]] }} />);
		expect(screen.getByText(`Issue list: ${contribution.views[0].id}`)).toBeTruthy();
		rerender(<PluginViewHost contribution={contribution} />);
		expect(screen.queryByText("Issue list: pane-claims")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: "Claims" }));
		expect(useWindowSidebarStore.getState().pluginSelection?.viewId).toBe("pane-claims");
	});
});
