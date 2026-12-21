// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";
import { PROVIDERS } from "@/types";

const mocks = vi.hoisted(() => ({
	rows: [] as WorkRow[],
	revealAgent: vi.fn(),
	toggleMute: vi.fn(),
	muted: false as boolean | undefined,
	renaming: vi.fn(),
}));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => ({ rows: mocks.rows, shown: mocks.rows.length, selected: undefined }),
	useRowName: (row: WorkRow | undefined) => row?.key ?? "",
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
}));
vi.mock("@/lib/agents/nextUpNavigation", () => ({ revealAgent: mocks.revealAgent }));
vi.mock("@/lib/agents/agentNotificationMute", () => ({
	useAgentNotificationsMute: (agentId: string | undefined) => ({
		muted: agentId === undefined ? undefined : mocks.muted,
		toggle: mocks.toggleMute,
	}),
}));
vi.mock("@/lib/agents/agentInstalls", () => ({
	useAvailableProviders: () => ["codex"],
	useVisibleProviders: () => ["codex"],
}));
vi.mock("@/lib/agents/fork", () => ({ forkAgent: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn() }));
vi.mock("@/components/agents/AgentRenameDialog", () => ({
	AgentRenameDialog: ({ open }: { open: boolean }) => {
		if (open) mocks.renaming();
		return null;
	},
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	mocks.muted = false;
});

function row(key: string, inApp: boolean): WorkRow {
	return {
		key,
		waits: false,
		atMs: 1_000,
		direct: {
			key,
			conversation: key,
			kind: "dm",
			with: [{ principal: "agent", kind: "agent", agentId: key, name: key }],
			newest: { seq: 1, atMs: 1_000, author: "agent", text: `${key} says`, files: 0 },
			unread: 0,
			lastReadSeq: 1,
			source: { profile: "local" },
			notSent: false,
		},
		...(inApp
			? {
					agent: {
						id: key,
						profile: "local",
						managed: false,
						leads: false,
						needsPerson: false,
						session: "live" as const,
						app: agentFixture({ id: key, provider: "claude" }),
					},
				}
			: {}),
	};
}

const named = (key: string) => screen.getByText(`${key} says`).closest("button") as HTMLButtonElement;
const entries = () => screen.queryAllByRole("menuitem").map((entry) => entry.textContent?.trim());

describe("the menu of a Work row (#2965)", () => {
	it("opens the agent's menu on a right-click: Rename first, then what the row offers", () => {
		mocks.rows = [row("mine", true)];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		expect(entries()).toEqual([
			t("common.agentRename.menu"),
			t("work.detail.showInSpace"),
			t("agents.notifications.mute"),
			`${t("agents.fork.toLabel", { label: PROVIDERS.codex.label })} · ${t("common.newConversation")}`,
		]);
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.detail.showInSpace") }));
		expect(mocks.revealAgent).toHaveBeenCalledWith("mine");
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it("mutes and unmutes the agent's alerts through their owner", () => {
		mocks.rows = [row("mine", true)];
		mocks.muted = true;
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("agents.notifications.unmute") }));
		expect(mocks.toggleMute).toHaveBeenCalledTimes(1);
	});

	it("has no menu for a conversation whose agent this app doesn't list, while nothing works for it", () => {
		mocks.rows = [row("elsewhere", false)];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("elsewhere"));
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it.each([
		["the Menu key", { key: "ContextMenu" }],
		["Shift+F10", { key: "F10", shiftKey: true }],
	])("opens from the keyboard with %s, and gives focus back to the row", async (_name, key) => {
		mocks.rows = [row("mine", true)];
		render(<WorkConversationList />);
		const button = named("mine");
		button.focus();
		fireEvent.keyDown(button, key);
		expect(screen.getByRole("menu")).toBeTruthy();
		fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
		expect(screen.queryByRole("menu")).toBeNull();
		// The menu hands focus back a moment after it is gone.
		await waitFor(() => expect(document.activeElement).toBe(button));
	});

	it("leaves F10 alone without Shift", () => {
		mocks.rows = [row("mine", true)];
		render(<WorkConversationList />);
		fireEvent.keyDown(named("mine"), { key: "F10" });
		expect(screen.queryByRole("menu")).toBeNull();
	});
});
