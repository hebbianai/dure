// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { forkAgent } from "@/lib/agents/fork";
import { currentLang, setLang, t } from "@/lib/i18n";
import { NONE_OPEN } from "@/lib/work/openConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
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
	pin: vi.fn(),
	copy: vi.fn(),
	openWindow: vi.fn(),
	muteHookCalled: vi.fn(),
	providersHookCalled: vi.fn(),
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
	setWorkRowPinned: mocks.pin,
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
	useWorkAgentProject: () => undefined,
}));
vi.mock("@/lib/agents/nextUpNavigation", () => ({
	revealAgent: mocks.revealAgent,
	agentSourcePaneOwnerId: () => "main:pane-1",
}));
vi.mock("@/lib/workspace/window/windows", () => ({ openAgentSessionWindow: mocks.openWindow }));
vi.mock("@/lib/agents/agentNotificationMute", () => ({
	useAgentNotificationsMute: (agentId: string | undefined) => {
		mocks.muteHookCalled(agentId);
		return {
			muted: agentId === undefined ? undefined : mocks.muted,
			toggle: mocks.toggleMute,
		};
	},
}));
vi.mock("@/lib/agents/agentInstalls", () => ({
	useAvailableProviders: () => {
		mocks.providersHookCalled();
		return ["codex"];
	},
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
	useStore.setState({ pinnedPanes: {} });
	useWorkNewStore.getState().close();
	mocks.muted = false;
	useWorkListChoices.setState(noChoices);
	useWorkConversationStore.setState({ ...NONE_OPEN, dragged: null, room: Number.POSITIVE_INFINITY });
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
	it("offers the unopened worker's actions and shows its fork in Work even over New", async () => {
		const worker = managedAgentFixture({ id: "worker", provider: "claude", runParent: { agentId: "lead" } });
		mocks.rows = [{ ...row("worker", true, worker), direct: undefined }];
		vi.mocked(forkAgent).mockResolvedValueOnce(agentFixture({ id: "fork" }));
		useWorkNewStore.setState({ open: true });
		render(<WorkConversationList />);
		fireEvent.contextMenu(screen.getByText("worker"));
		const fork = t("agents.fork.toLabel", { label: PROVIDERS.codex.label });
		expect(entries()).toEqual(expect.arrayContaining([
			t("common.agentRename.menu"), t("common.hideFromList"), t("agents.notifications.mute"),
			t("common.deleteAgent"), `${fork} · ${t("common.newConversation")}`,
		]));
		fireEvent.click(screen.getByText(fork));
		await waitFor(() => expect(useWorkConversationStore.getState().selected).toBe("local\nfork"));
		expect(forkAgent).toHaveBeenCalledExactlyOnceWith("worker", "codex");
		expect(useWorkNewStore.getState().open).toBe(false);
		expect(mocks.revealAgent).not.toHaveBeenCalled();
	});

	it("opens the agent's menu on a right-click: Rename first, then what the row offers", () => {
		mocks.rows = [row("mine", true)];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		expect(entries()).toEqual([
			t("common.agentRename.menu"),
			t("work.row.section"),
			t("agents.manager.moveUnder"),
			t("workspace.pane.pin"),
			t("work.row.markUnread"),
			t("work.conversations.openBeside"),
			t("agents.notifications.mute"),
			t("sessions.actions.copyConversationId"),
			t("work.conversation.copyAgentId"),
			t("common.hideFromList"),
			t("common.deleteAgent"),
			`${t("agents.fork.toLabel", { label: PROVIDERS.codex.label })} · ${t("common.newConversation")}`,
		]);
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.row.markUnread") }));
		expect(mocks.revealAgent).not.toHaveBeenCalled();
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it("puts the pending pull request choice next to Keep awake only while the menu is open", () => {
		const language = currentLang();
		setLang("en");
		const agent = managedAgentFixture({ id: "maple" });
		useStore.setState({ agents: [agent] });
		try {
			mocks.rows = [row("maple", true, agent)];
			render(<WorkConversationList />);
			expect(entries()).toEqual([]);
			fireEvent.contextMenu(named("maple"));
			const awake = screen.getByRole("menuitem", { name: t("agents.keepAwake.on") });
			expect(awake.nextElementSibling?.textContent?.trim()).toBe("Follow its pull request");
		} finally {
			cleanup();
			setLang(language);
			useStore.setState({ agents: [] });
		}
	});

	it("pins from the row and unpins from the title through the same action", () => {
		const current = row("mine", true);
		mocks.rows = [current];
		const list = render(<WorkConversationList />);
		fireEvent.contextMenu(named("mine"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("workspace.pane.pin") }));
		expect(mocks.pin).toHaveBeenCalledExactlyOnceWith(current, true);
		list.unmount();
		if (!current.agent) throw new Error("Missing agent");
		const pinned = { ...current, agent: { ...current.agent, pinned: 0 } };
		render(<WorkConversationTitle row={pinned} name="Dure lead" />);
		fireEvent.keyDown(screen.getByRole("button", { name: "Dure lead" }), { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t("workspace.pane.unpin") }));
		expect(mocks.pin).toHaveBeenLastCalledWith(pinned, false);
	});

	it("offers Move up and Move down in the row menu for pinned rows and updates the pin order (#5685)", () => {
		const first = row("first", true);
		const second = row("second", true);
		if (!first.agent || !second.agent) throw new Error("Missing agents");
		first.agent.pinned = 0;
		second.agent.pinned = 1;
		useStore.getState().setAgentPinned("local", "first", true);
		useStore.getState().setAgentPinned("local", "second", true);
		mocks.rows = [first, second];
		const rendered = render(<WorkConversationList />);

		// Top pinned row: Move up disabled, Move down enabled.
		fireEvent.contextMenu(named("first"));
		expect(screen.getByRole("menuitem", { name: t("work.row.moveUp") }).getAttribute("aria-disabled")).toBe("true");
		const moveDown = screen.getByRole("menuitem", { name: t("work.row.moveDown") });
		expect(moveDown.getAttribute("aria-disabled")).toBeNull();
		fireEvent.click(moveDown);
		expect(Object.keys(useStore.getState().pinnedPanes)).toEqual([
			"@agent:local\nsecond",
			"@agent:local\nfirst",
		]);

		// Bottom pinned row: Move up enabled, Move down disabled.
		useStore.setState({ pinnedPanes: {} });
		useStore.getState().setAgentPinned("local", "first", true);
		useStore.getState().setAgentPinned("local", "second", true);
		fireEvent.contextMenu(named("second"));
		expect(screen.getByRole("menuitem", { name: t("work.row.moveDown") }).getAttribute("aria-disabled")).toBe("true");
		const moveUp = screen.getByRole("menuitem", { name: t("work.row.moveUp") });
		expect(moveUp.getAttribute("aria-disabled")).toBeNull();
		fireEvent.click(moveUp);
		expect(Object.keys(useStore.getState().pinnedPanes)).toEqual([
			"@agent:local\nsecond",
			"@agent:local\nfirst",
		]);

		// Single pinned row: both Move up and Move down are disabled.
		rendered.unmount();
		mocks.rows = [first];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("first"));
		expect(screen.getByRole("menuitem", { name: t("work.row.moveUp") }).getAttribute("aria-disabled")).toBe("true");
		expect(screen.getByRole("menuitem", { name: t("work.row.moveDown") }).getAttribute("aria-disabled")).toBe("true");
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

	it("copies the remote agent's full ID from a direct conversation without a local agent", () => {
		const remote = row("elsewhere", false);
		if (!remote.direct) throw new Error("Missing conversation");
		const agentId = "agent-0123456789abcdef0123456789abcdef";
		mocks.rows = [{ ...remote, direct: {
			...remote.direct,
			source: { profile: "remote" },
			with: [{ principal: "agent", kind: "agent", agentId, name: "elsewhere" }],
		} }];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("elsewhere"));
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.conversation.copyAgentId") }));
		expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(agentId);
		expect(useWorkConversationStore.getState().selected).toBeNull();
	});

	it("never copies a conversation key when there is no agent ID", () => {
		const missing = row("elsewhere", false);
		if (!missing.direct) throw new Error("Missing conversation");
		mocks.rows = [{ ...missing, direct: { ...missing.direct, with: [] } }];
		render(<WorkConversationList />);
		fireEvent.contextMenu(named("elsewhere"));
		expect(entries()).toContain(t("sessions.actions.copyConversationId"));
		expect(entries()).not.toContain(t("work.conversation.copyAgentId"));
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

	it("keeps the unread reminder when there is no room to open the row beside another", () => {
		mocks.rows = [row("mine", true), row("other", true)];
		render(<WorkConversationList />);
		fireEvent.click(named("mine"));
		act(() => useWorkConversationStore.getState().fits(1));
		fireEvent.contextMenu(named("other"));
		fireEvent.click(screen.getByText(t("work.row.markUnread")));
		const unread = t("work.conversations.unread", { count: 1 });
		expect(named("other").textContent).toContain(unread);
		fireEvent.click(named("other"), { ctrlKey: true });
		expect(useWorkConversationStore.getState()).toMatchObject({ columns: ["mine"], selected: "mine" });
		expect(named("other").textContent).toContain(unread);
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

	it("opens the same row actions menu from the discoverable ⋯ button without selecting the row", () => {
		mocks.rows = [row("mine", true), row("elsewhere", false)];
		render(<WorkConversationList />);
		const actionsButtons = screen.getAllByRole("button", { name: t("work.row.actions") });
		expect(actionsButtons).toHaveLength(2);

		// Agent row ⋯ button opens the full right-click menu without selecting the row.
		fireEvent.click(actionsButtons[0]);
		expect(entries()).toEqual([
			t("common.agentRename.menu"),
			t("work.row.section"),
			t("agents.manager.moveUnder"),
			t("workspace.pane.pin"),
			t("work.row.markUnread"),
			t("work.conversations.openBeside"),
			t("agents.notifications.mute"),
			t("sessions.actions.copyConversationId"),
			t("work.conversation.copyAgentId"),
			t("common.hideFromList"),
			t("common.deleteAgent"),
			`${t("agents.fork.toLabel", { label: PROVIDERS.codex.label })} · ${t("common.newConversation")}`,
		]);
		expect(useWorkConversationStore.getState().selected).toBeNull();
		fireEvent.click(screen.getByRole("menuitem", { name: t("workspace.pane.pin") }));
		expect(mocks.pin).toHaveBeenCalledExactlyOnceWith(mocks.rows[0], true);
		expect(screen.queryByRole("menu")).toBeNull();

		// Non-agent row ⋯ button opens its row menu too.
		fireEvent.click(actionsButtons[1]);
		expect(entries()).toContain(t("common.hideFromList"));
		expect(entries()).not.toContain(t("common.deleteAgent"));
		fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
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
			t("work.conversation.copyAgentId"),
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
		expect(mocks.openWindow).toHaveBeenCalledExactlyOnceWith("mine", "Dure lead", "main:pane-1");
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it.each([
		["work.conversation.copySessionId", "session-mine"],
		["work.conversation.copyAgentId", "mine"],
	] as const)("copies %s from the title separately from the provider conversation", (label, expected) => {
		const app = agentFixture({ id: "mine", sessionId: "session-mine", conversationId: "provider-id" });
		render(<WorkConversationTitle row={row("mine", true, app)} name="Dure lead" />);
		fireEvent.keyDown(screen.getByRole("button", { name: "Dure lead" }), { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t(label) }));
		expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(expected);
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
		const { container } = render(<WorkConversationTitle row={row("elsewhere", false)} name="Remote" />);
		expect(screen.getByRole("heading", { name: "Remote" })).toBeTruthy();
		expect(screen.queryByRole("button")).toBeNull();
		expect(container.querySelector("[data-provider]")).toBeNull();
	});

	it("shows the agent's provider logo beside the title in the header", () => {
		const app = agentFixture({ id: "mine", provider: "antigravity" });
		const { container } = render(<WorkConversationTitle row={row("mine", true, app)} name="Dure lead" />);
		const button = screen.getByRole("button", { name: "Dure lead" });
		expect(button.querySelector('[data-provider="antigravity"]')).not.toBeNull();
		expect(container.querySelector('[data-provider="antigravity"]')).not.toBeNull();
	});

	it("defers menu-only hooks until a row menu is actually opened", () => {
		mocks.rows = [row("mine", true), row("other", true)];
		render(<WorkConversationList />);
		expect(mocks.muteHookCalled).not.toHaveBeenCalled();
		const providersBeforeOpen = mocks.providersHookCalled.mock.calls.length;

		fireEvent.contextMenu(named("mine"));
		expect(mocks.muteHookCalled).toHaveBeenCalledWith("mine");
		expect(mocks.providersHookCalled.mock.calls.length).toBeGreaterThan(
			providersBeforeOpen,
		);
	});
});
