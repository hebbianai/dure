// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { isAgentPinned } from "@/lib/agents/agentPin";
import { t } from "@/lib/i18n";
import { NONE_OPEN } from "@/lib/work/openConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { noChoices, organizeWorkRows } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture } from "@/test/agentFixtures";
import { PROVIDERS } from "@/types";

const mocks = vi.hoisted(() => ({
	rows: [] as WorkRow[],
	revealAgent: vi.fn(),
	toggleMute: vi.fn(),
	muted: false as boolean | undefined,
	renaming: vi.fn(),
	remove: vi.fn(),
	copy: vi.fn(),
	openWindow: vi.fn(),
}));
vi.mock("@/lib/agents/agentRemovalDialog", () => ({ openAgentRemovalDialog: mocks.remove }));
vi.mock("@/lib/platform/clipboardWrite", () => ({ copyTextToClipboard: mocks.copy }));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => {
		const choices = useWorkListChoices();
		const list = { rows: mocks.rows, every: mocks.rows };
		return { ...list, ...organizeWorkRows(list, choices), choices, selected: undefined };
	},
	useRowName: (row: WorkRow | undefined) => row?.key ?? "",
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
}));
vi.mock("@/lib/agents/nextUpNavigation", () => ({
	revealAgent: mocks.revealAgent,
	agentSourcePaneOwnerId: () => "main:pane-1",
}));
vi.mock("@/lib/workspace/window/windows", () => ({ openAgentSessionWindow: mocks.openWindow }));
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
	useWorkListChoices.setState(noChoices);
	useWorkConversationStore.setState({ ...NONE_OPEN, dragged: null, room: Number.POSITIVE_INFINITY });
	useStore.setState({ pinnedPanes: {} });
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
			t("work.row.section"),
			t("agents.manager.moveUnder"),
			t("work.row.markUnread"),
			t("workspace.pane.pin"),
			t("work.conversations.openBeside"),
			t("agents.notifications.mute"),
			t("sessions.actions.copyConversationId"),
			t("common.hideFromList"),
			t("common.deleteAgent"),
			`${t("agents.fork.toLabel", { label: PROVIDERS.codex.label })} · ${t("common.newConversation")}`,
		]);
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.row.markUnread") }));
		expect(mocks.revealAgent).not.toHaveBeenCalled();
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it("pins the row's agent and unpins it, in the record its pane's pin reads (#2651)", () => {
		mocks.rows = [row("mine", true)];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("workspace.pane.pin") }));
		expect(isAgentPinned(useStore.getState().pinnedPanes, "local", "mine")).toBe(true);
		// The row shows its pin before its time.
		expect(named("mine").querySelector(`[aria-label="${t("spaces.pane.pinned")}"]`)).not.toBeNull();
		fireEvent.contextMenu(named("mine"));
		expect(entries()).not.toContain(t("workspace.pane.pin"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("workspace.pane.unpin") }));
		expect(isAgentPinned(useStore.getState().pinnedPanes, "local", "mine")).toBe(false);
		expect(named("mine").querySelector(`[aria-label="${t("spaces.pane.pinned")}"]`)).toBeNull();
	});

	it("mutes and unmutes the agent's alerts through their owner", () => {
		mocks.rows = [row("mine", true)];
		mocks.muted = true;
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("agents.notifications.unmute") }));
		expect(mocks.toggleMute).toHaveBeenCalledTimes(1);
	});

	it("copies a short ID and hides and restores a conversation with no registered agent", () => {
		mocks.rows = [row("elsewhere", false)];
		const direct = mocks.rows[0].direct;
		if (!direct) throw new Error("Missing conversation");
		mocks.rows[0] = { ...mocks.rows[0], direct: { ...direct, conversation: "dm-0123456789abcdef" } };
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("elsewhere"));
		expect(entries()).not.toContain(t("common.deleteAgent"));
		fireEvent.click(screen.getByText(t("sessions.actions.copyConversationId")));
		expect(mocks.copy).toHaveBeenCalledExactlyOnceWith("01234567");
		fireEvent.contextMenu(named("elsewhere"));
		fireEvent.click(screen.getByText(t("common.hideFromList")));
		expect(screen.queryByText("elsewhere says")).toBeNull();
		fireEvent.click(screen.getByText(t("work.row.hidden", { count: 1 })));
		fireEvent.contextMenu(named("elsewhere"));
		fireEvent.click(screen.getByText(t("work.row.restore")));
		expect(named("elsewhere")).toBeTruthy();
		expect(mocks.remove).not.toHaveBeenCalled();
	});

	it("opens the bound agent with its pane owner without navigating to its Space", () => {
		const bound = row("mine", true);
		if (!bound.agent) throw new Error("Missing agent");
		bound.agent.app = managedAgentFixture({ id: "mine" });
		mocks.rows = [bound];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		fireEvent.click(screen.getByText(t("common.openInNewWindow")));
		expect(mocks.openWindow).toHaveBeenCalledExactlyOnceWith("mine", "mine", "main:pane-1");
		expect(mocks.revealAgent).not.toHaveBeenCalled();
	});

	it("moves to a named section and shows the checked choice until ungrouped", async () => {
		mocks.rows = [row("mine", true), row("another", false)];
		render(<WorkConversationList />);
		const openMove = () => {
			fireEvent.contextMenu(named("mine"));
			fireEvent.click(screen.getByText(t("work.row.section")));
		};
		openMove();
		fireEvent.click(screen.getByText(`${t("work.row.create")}…`));
		const input = await screen.findByRole("textbox");
		fireEvent.change(input, { target: { value: "Build" } });
		fireEvent.keyDown(input, { key: "Enter" });
		expect(screen.getByRole("heading", { name: "Build" })).toBeTruthy();
		openMove();
		expect(screen.getByRole("menuitemradio", { name: "Build", checked: true })).toBeTruthy();
		fireEvent.click(screen.getByRole("menuitemradio", { name: t("work.row.ungrouped") }));
		expect(screen.queryByRole("heading", { name: "Build" })).toBeNull();
	});

	it("takes removal through the agent confirmation dialog", async () => {
		mocks.rows = [row("mine", true)];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		fireEvent.click(screen.getByText(t("common.deleteAgent")));
		await waitFor(() => expect(mocks.remove).toHaveBeenCalledExactlyOnceWith(mocks.rows[0].agent?.app));
	});

	it("opens the row beside the open conversations, and it is no reminder any more", () => {
		mocks.rows = [row("mine", true), row("far", false)];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("far"));
		fireEvent.click(screen.getByText(t("work.row.markUnread")));
		fireEvent.contextMenu(named("far"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.conversations.openBeside") }));
		expect(useWorkConversationStore.getState()).toMatchObject({ columns: ["far"], selected: "far" });
		expect(named("far").textContent).not.toContain(t("work.conversations.unread", { count: 1 }));
	});

	it("offers nothing beside where there is no room: the entry says so, and the platform's key opens nothing", () => {
		mocks.rows = [row("mine", true), row("other", true)];
		render(<WorkConversationList />);
		fireEvent.click(named("mine"));
		act(() => useWorkConversationStore.getState().fits(1));
		fireEvent.contextMenu(named("other"));
		const entry = screen.getByRole("menuitem", { name: t("work.conversations.noRoomBeside") });
		expect(entry.getAttribute("aria-disabled")).toBe("true");
		expect(screen.queryByRole("menuitem", { name: t("work.conversations.openBeside") })).toBeNull();
		fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
		fireEvent.click(named("other"), { metaKey: true });
		expect(useWorkConversationStore.getState()).toMatchObject({ columns: ["mine"], selected: "mine" });
	});

	it("opens beside on a click with the platform's key, and carries the row when it is dragged", () => {
		mocks.rows = [row("mine", true), row("other", true)];
		render(<WorkConversationList />);
		fireEvent.click(named("mine"));
		fireEvent.click(named("other"), { ctrlKey: true });
		expect(useWorkConversationStore.getState()).toMatchObject({ columns: ["mine", "other"], selected: "other" });
		fireEvent.click(named("mine"), { metaKey: true });
		expect(useWorkConversationStore.getState().columns).toEqual(["other", "mine"]);

		const carried = new Map<string, string>();
		const dataTransfer = { effectAllowed: "none", setData: (type: string, value: string) => void carried.set(type, value) };
		expect(named("other").draggable).toBe(true);
		fireEvent.dragStart(named("other"), { dataTransfer });
		expect([...carried.values()]).toEqual(["other"]);
		expect(useWorkConversationStore.getState().dragged).toBe("other");
		fireEvent.dragEnd(named("other"), { dataTransfer });
		expect(useWorkConversationStore.getState().dragged).toBeNull();
	});

	it("clears only the personal unread reminder when the row opens", () => {
		mocks.rows = [row("mine", true)];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		fireEvent.click(screen.getByText(t("work.row.markUnread")));
		expect(named("mine").textContent).toContain(t("work.conversations.unread", { count: 1 }));
		fireEvent.click(named("mine"));
		expect(named("mine").textContent).not.toContain(t("work.conversations.unread", { count: 1 }));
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
