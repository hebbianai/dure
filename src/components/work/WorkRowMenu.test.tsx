// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { agentFixture, managedAgentFixture } from "@/test/agentFixtures";
import { PROVIDERS } from "@/types";

const mocks = vi.hoisted(() => ({
	rows: [] as WorkRow[],
	revealAgent: vi.fn(),
	toggleMute: vi.fn(),
	muted: false as boolean | undefined,
	renaming: vi.fn(),
	openWindow: vi.fn(),
	copy: vi.fn(),
	remove: vi.fn(),
}));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => ({ rows: mocks.rows, shown: mocks.rows.length, selected: undefined }),
	useRowName: (row: WorkRow | undefined) => row?.key ?? "",
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
}));
vi.mock("@/components/agents/useNextUp", () => ({
	useAgentRevealTargets: () => new Map([["mine", { kind: "pane", desktopId: "desk", panelId: "pane" }]]),
}));
vi.mock("@/lib/workspace/window/windows", () => ({ openAgentSessionWindow: mocks.openWindow }));
vi.mock("@/lib/platform/clipboardWrite", () => ({ copyTextToClipboard: mocks.copy }));
vi.mock("@/lib/agents/agentRemovalDialog", () => ({ openAgentRemovalDialog: mocks.remove }));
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

import { WorkConversationTitle } from "@/components/work/WorkRowMenu";
import { WorkConversationList } from "@/components/work/WorkConversationList";

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	mocks.muted = false;
});

function row(key: string, inApp: boolean, app = agentFixture({ id: key, provider: "claude" })): WorkRow {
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
						app,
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
			t("workspace.pane.pin"),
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

describe("the Work conversation title", () => {
	it("omits the window action for an unsupported session and restores focus on Escape", async () => {
		const current = row("mine", true);
		render(<WorkConversationTitle row={current} name="Dure lead" />);
		const title = screen.getByRole("button", { name: "Dure lead" });
		title.focus();
		fireEvent.keyDown(title, { key: "Enter" });
		expect(title.getAttribute("aria-expanded")).toBe("true");
		expect(entries()).toEqual([
			t("common.agentRename.menu"),
			t("workspace.pane.pin"),
			t("work.conversation.copySessionId"),
			t("agents.notifications.mute"),
			`${t("agents.fork.toLabel", { label: PROVIDERS.codex.label })} · ${t("common.newConversation")}`,
			t("common.deleteAgent"),
		]);
		fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
		await waitFor(() => expect(document.activeElement).toBe(title));
		expect(title.getAttribute("aria-expanded")).toBe("false");
	});

	it("opens the existing session view with the title and source pane from Open in new window", () => {
		const current = row("mine", true, managedAgentFixture({ id: "mine" }));
		render(<WorkConversationTitle row={current} name="Dure lead" />);
		fireEvent.keyDown(screen.getByRole("button", { name: "Dure lead" }), { key: "ArrowDown" });
		expect(entries()).not.toContain(t("work.detail.showInSpace"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("common.openInNewWindow") }));
		expect(mocks.openWindow).toHaveBeenCalledExactlyOnceWith("mine", "Dure lead", "desk:pane");
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it("copies the selected session ID directly, keeping the conversation ID separate", () => {
		const app = agentFixture({ id: "mine", sessionId: "session-mine", conversationId: "provider-id" });
		render(<WorkConversationTitle row={row("mine", true, app)} name="Dure lead" />);
		fireEvent.keyDown(screen.getByRole("button", { name: "Dure lead" }), { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.conversation.copySessionId") }));
		expect(mocks.copy).toHaveBeenCalledExactlyOnceWith("session-mine");
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it("closes the menu before requesting confirmation for this agent", async () => {
		const app = managedAgentFixture({ id: "mine" });
		render(<WorkConversationTitle row={row("mine", true, app)} name="Dure lead" />);
		fireEvent.keyDown(screen.getByRole("button", { name: "Dure lead" }), { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t("common.deleteAgent") }));
		expect(screen.queryByRole("menu")).toBeNull();
		await waitFor(() => expect(mocks.remove).toHaveBeenCalledExactlyOnceWith(app));
	});

	it("opens Rename after closing the dropdown", async () => {
		render(<WorkConversationTitle row={row("mine", true)} name="Dure lead" />);
		fireEvent.pointerDown(screen.getByRole("button", { name: "Dure lead" }), { button: 0 });
		fireEvent.click(screen.getByRole("menuitem", { name: t("common.agentRename.menu") }));
		expect(screen.queryByRole("menu")).toBeNull();
		await waitFor(() => expect(mocks.renaming).toHaveBeenCalled());
	});

	it("keeps a conversation without an app agent as a plain heading", () => {
		render(<WorkConversationTitle row={row("elsewhere", false)} name="Remote" />);
		expect(screen.getByRole("heading", { name: "Remote" })).toBeTruthy();
		expect(screen.queryByRole("button")).toBeNull();
	});
});
