// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
	message: vi.fn(),
	open: vi.fn(),
}));
vi.mock("@/lib/agents/agentInstalls", () => ({
	useAvailableProviders: () => ["claude", "codex"],
}));

vi.mock("@/lib/spaces/spacesActions", async (importOriginal) => {
	const original =
		await importOriginal<typeof import("@/lib/spaces/spacesActions")>();
	return {
		...original,
		buildSpaceMenu: vi.fn(original.buildSpaceMenu),
	};
});

import {
	OpenSpaceRow,
	type SpaceMenuHandlers,
	type SpaceRowView,
} from "@/components/spaces/SpacesRows";
import { buildSpaceMenu } from "@/lib/spaces/spacesActions";
import { useStore } from "@/store";

const menuBuildCalls = () => vi.mocked(buildSpaceMenu).mock.calls.length;

const handlers: SpaceMenuHandlers = {
	onViewDiff: vi.fn(),
	onMoveToDesktop: vi.fn(),
	onMoveToNewDesktop: vi.fn(),
	onPromoteManaged: vi.fn(),
	onSwitchAccount: vi.fn(),
	onClose: vi.fn(),
};

const space: SpaceRowView = {
	key: "term:standalone-1",
	desktopId: "desktop-1",
	desktopName: "One",
	kind: "term",
	title: "Codex",
	detail: "detail",
	detailSource: "activity",
	cwd: "/repo",
	projectId: undefined,
	projectName: "repo",
	relativePath: "/repo",
	branch: undefined,
	hostId: undefined,
	hostLabel: "local",
	hostBuild: undefined,
	provider: "codex",
	managedPromotion: "eligible",
	displayState: "waiting",
	unread: false,
	agentId: undefined,
	activityAt: undefined,
};

function openRow() {
	return (
		<OpenSpaceRow
			space={space}
			canViewDiff={false}
			pickedRun={undefined}
			isContextTarget={false}
			selectionCount={1}
			promotionEligibleCount={1}
			promotionDeferredCount={0}
			promotionBusy={false}
			onSpaceClick={vi.fn()}
			onContextMenuOpenChange={vi.fn()}
			onRowDragStart={vi.fn()}
			onRowDragEnd={vi.fn()}
			menuHandlers={handlers}
		/>
	);
}

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

describe("OpenSpaceRow lazy context menu", () => {
	it("does not build menu entries or subscribe menu inputs before opening", () => {
		useStore.setState({ accounts: [], activeAccounts: {} });
		render(openRow());
		expect(menuBuildCalls()).toBe(0);
	});

	it("builds the menu when it opens and routes its actions", async () => {
		useStore.setState({ accounts: [], activeAccounts: {} });
		const { container } = render(openRow());
		fireEvent.contextMenu(
			container.querySelector(`[data-space-key="${space.key}"]`) as Element,
		);
		expect(
			await screen.findByRole("menuitem", { name: "관리 세션으로 전환" }),
		).toBeTruthy();
		expect(menuBuildCalls()).toBeGreaterThan(0);
	});

	it("treats the checked credential as a semantic no-op", async () => {
		useStore.setState({
			accounts: [
				{
					id: "account-current",
					provider: "codex",
					name: "Current account",
					dir: "/tmp/account-current",
				},
				{
					id: "account-other",
					provider: "codex",
					name: "Other account",
					dir: "/tmp/account-other",
				},
			],
			activeAccounts: { codex: "account-current" },
		});
		const { container } = render(openRow());
		fireEvent.contextMenu(
			container.querySelector(`[data-space-key="${space.key}"]`) as Element,
		);

		fireEvent.click(
			await screen.findByRole("menuitem", { name: "Current account" }),
		);

		expect(handlers.onSwitchAccount).not.toHaveBeenCalled();
	});
});
