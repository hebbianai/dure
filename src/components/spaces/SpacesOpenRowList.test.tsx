// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Agent } from "@/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn(), open: vi.fn() }));
vi.mock("@/lib/workspace/dock", () => ({
	openAgentPanelOnDesktop: vi.fn(),
}));
vi.mock("@/lib/agents/agentInstalls", () => ({
	useAvailableProviders: () => ["claude", "codex"],
}));

import {
	type SpacesRowListBindings,
	SpacesOpenRowList,
} from "@/components/spaces/SpacesOpenRowList";
import { useSpaces } from "@/components/spaces/useSpaces";
import { useSpacesCollapsedGroups } from "@/lib/spaces/spacesCollapsedGroupsStore";
import { useStore } from "@/store";

function agent(
	id: string,
	sessionId: string,
	runParent?: Agent["runParent"],
): Agent {
	return {
		id,
		name: id,
		provider: "claude",
		projectId: "repo",
		worktreePath: "/repo",
		branch: "main",
		sessionId,
		sessionKind: "pty",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			sessionId,
			workspaceId: "ws",
		},
		...(runParent ? { runParent } : {}),
	};
}

const parent = { sessionId: "s-lead", workspaceId: "ws" };

function seed() {
	// Store order is start order: work-551, work-552, work-553.
	const agents = [
		agent("lead", "s-lead"),
		agent("work-551", "s-551", parent),
		agent("work-552", "s-552", parent),
		agent("work-553", "s-553", parent),
		agent("solo", "s-solo"),
	];
	// Dockview order scatters the workers around the lead.
	const panelOrder = ["work-553", "solo", "lead", "work-551", "work-552"];
	useStore.setState({
		spaces: [{ id: "desk-1", name: "Build" }],
		activeSpaceId: "desk-1",
		projects: [{ id: "repo", name: "Repo", path: "/repo", kind: "local", isRepo: true }],
		agents,
		layouts: {
			"desk-1": {
				panels: Object.fromEntries(
					panelOrder.map((id) => [`agent:${id}`, { contentComponent: "agent", params: {} }]),
				),
			},
		},
		// The provider's terminal title is the same for every worker.
		sessionTitle: Object.fromEntries(
			agents.map((entry) => [entry.sessionId, "Claude Code"]),
		),
	});
}

const bindings: SpacesRowListBindings = {
	selectedTerminals: 0,
	diffCapabilities: new Map(),
	selected: new Set(),
	contextMenuKey: null,
	conversionBusyKeys: new Set(),
	selectedPromotionEligible: 0,
	selectedPromotionDeferred: 0,
	onSpaceClick: vi.fn(),
	onContextMenuOpenChange: vi.fn(),
	onRowDragStart: vi.fn(),
	onRowDragEnd: vi.fn(),
	menuHandlers: {
		onViewDiff: vi.fn(),
		onMoveToDesktop: vi.fn(),
		onMoveToNewDesktop: vi.fn(),
		onPromoteManaged: vi.fn(),
		onSwitchAccount: vi.fn(),
		onClose: vi.fn(),
	},
	closeConfirm: null,
	onCloseConfirm: vi.fn(),
	onCloseCancel: vi.fn(),
};

function Sidebar() {
	const rows = useSpaces();
	return <SpacesOpenRowList spaces={rows} {...bindings} />;
}

function drawnRows(): string[] {
	return [...document.querySelectorAll<HTMLElement>("[data-space-key]")].map(
		(row) => row.dataset.spaceKey ?? "",
	);
}

afterEach(() => {
	cleanup();
	useSpacesCollapsedGroups.setState({ collapsed: {} });
	useStore.setState({ agents: [], layouts: {}, projects: [], sessionTitle: {}, focusCtx: null });
});

it("leaves leads and workers in their original pane slots", () => {
	seed();
	render(<Sidebar />);
	expect(drawnRows()).toEqual(["agent:work-553", "agent:solo", "agent:lead", "agent:work-551", "agent:work-552"]);
});
describe("picked rows", () => {
	function PickedSidebar(
		props: Pick<SpacesRowListBindings, "selected" | "closeConfirm">,
	) {
		const rows = useSpaces();
		return (
			<SpacesOpenRowList spaces={rows} {...bindings} {...props} />
		);
	}

	function runs(): Record<string, string | undefined> {
		return Object.fromEntries(
			[...document.querySelectorAll<HTMLElement>("[data-space-key]")].map(
				(row) => [row.dataset.spaceKey ?? "", row.dataset.spaceSelected],
			),
		);
	}

	it("draws adjacent picks as one surface, split by a close question", () => {
		seed();
		const every = new Set([
			"agent:solo",
			"agent:lead",
			"agent:work-551",
			"agent:work-552",
			"agent:work-553",
		]);
		const { rerender } = render(
			<PickedSidebar selected={every} closeConfirm={null} />,
		);
		expect(runs()).toEqual({
			"agent:work-553": "first", "agent:solo": "middle", "agent:lead": "middle",
			"agent:work-551": "middle", "agent:work-552": "last",
		});

		rerender(
			<PickedSidebar
				selected={every}
				closeConfirm={{
					anchorKey: "agent:work-551",
					question: "End it?",
					confirmLabel: "End",
					busy: false,
				}}
			/>,
		);
		expect(runs()["agent:work-551"]).toBe("last");
		expect(runs()["agent:work-552"]).toBe("alone");
	});
});
