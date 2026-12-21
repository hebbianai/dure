// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { t } from "@/lib/i18n";
import {
	conversationKey,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamMessage,
	type TeamPrincipal,
} from "@/lib/team/teamModel";

const clipboard = vi.hoisted(() => ({ writeText: vi.fn(async (_text: string) => {}) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => clipboard);
const toast = vi.hoisted(() => ({ showToast: vi.fn(), showErrorToast: vi.fn() }));
vi.mock("@/lib/toast", () => toast);

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

const MINA: TeamPrincipal = { kind: "person", id: "mina", name: "Mina", handle: "mina" };
const THEO: TeamPrincipal = { kind: "agent", id: "theo", name: "Theo", handle: "theo", owner: "mina", mentionableBy: "owner" };
const C = conversationKey("o", "c");
/** A conversation of two: no threads, and nobody to name. */
const GRANTED = ["message.post", "reaction.add"];

function snapshot(): TeamChannelsSnapshot {
	return {
		viewer: "mina",
		organizations: [{ id: "o", name: "Mina", personal: true, granted: [] }],
		organizationMembers: new Map([["o", ["mina", "theo"]]]),
		directory: new Map([
			["mina", MINA],
			["theo", THEO],
		]),
		conversations: new Map([
			[
				"o",
				[
					{
						key: C,
						conversation: { id: "c", kind: "dm", visibility: "private", lastSeq: 2 },
						lastReadSeq: 2,
						unread: 0,
						mentions: 0,
						granted: GRANTED,
					},
				],
			],
		]),
		members: new Map([[C, ["mina", "theo"]]]),
		messages: new Map(),
		milestones: new Map(),
	};
}

const message = (extra: Partial<TeamMessage> = {}): TeamMessage => ({
	id: "c:1",
	conversation: "c",
	seq: 1,
	author: "theo",
	body: "The **release** can go out tomorrow.",
	mentions: [],
	clientId: "x",
	createdAtMs: 0,
	replies: 0,
	...extra,
});

function show(value: TeamMessage) {
	const actions = { edit: vi.fn(async () => ({ taken: true })) } as unknown as TeamChannelsActions;
	render(
		<TeamChannelsProvider source={{ snapshot: snapshot(), actions }}>
			<TeamMessageRow
				conversation={C}
				message={value}
				grouped={false}
				granted={GRANTED}
				inThread={false}
				onOpenThread={vi.fn()}
			/>
		</TeamChannelsProvider>,
	);
	return screen.getByRole("article");
}

const menuItem = (name: string) => screen.queryByRole("menuitem", { name });

describe("copying a message", () => {
	it("copies its words as they were written, from its button, and says so there", async () => {
		show(message());
		const copy = screen.getByRole("button", { name: t("common.copy") });
		await act(async () => {
			fireEvent.click(copy);
		});
		expect(clipboard.writeText).toHaveBeenCalledWith("The **release** can go out tomorrow.");
		expect(copy.querySelector(".lucide-check")).not.toBeNull();
		expect(toast.showToast).not.toHaveBeenCalled();
	});

	it("says that the clipboard refused it", async () => {
		clipboard.writeText.mockRejectedValueOnce(new Error("denied"));
		show(message());
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("common.copy") }));
		});
		expect(toast.showErrorToast).toHaveBeenCalledWith(t("common.copyToClipboardFailed"));
	});

	it("offers none for files alone or a deleted message", () => {
		show(message({ body: "" }));
		expect(screen.queryByRole("button", { name: t("common.copy") })).toBeNull();
		cleanup();
		show(message({ body: "", deletedAtMs: 1 }));
		expect(screen.queryByRole("button", { name: t("common.copy") })).toBeNull();
	});
});

describe("a right-click on a message", () => {
	it("offers what its buttons do, in words", async () => {
		const row = show(message({ author: "mina" }));
		fireEvent.contextMenu(row);
		expect(menuItem(t("team.message.edit"))).not.toBeNull();
		expect(menuItem(t("team.message.delete"))).not.toBeNull();
		// No thread between two.
		expect(menuItem(t("team.message.reply"))).toBeNull();
		fireEvent.click(menuItem(t("common.copy")) as HTMLElement);
		// Once the menu is closed.
		await waitFor(() => expect(toast.showToast).toHaveBeenCalledWith(t("common.copiedToClipboard")));
		expect(clipboard.writeText).toHaveBeenCalledWith("The **release** can go out tomorrow.");
	});

	it("offers an agent's message to copy, and nothing that is the author's", () => {
		fireEvent.contextMenu(show(message()));
		expect(menuItem(t("common.copy"))).not.toBeNull();
		expect(menuItem(t("team.message.edit"))).toBeNull();
		expect(menuItem(t("team.message.delete"))).toBeNull();
	});

	it("leaves the field the focus when Edit is chosen", async () => {
		const row = show(message({ author: "mina" }));
		fireEvent.contextMenu(row);
		fireEvent.click(menuItem(t("team.message.edit")) as HTMLElement);
		const field = await screen.findByRole("textbox", { name: t("team.message.editLabel") });
		expect(document.activeElement).toBe(field);
		// Its own right-click is the field's while it is edited.
		fireEvent.contextMenu(row);
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it("is the system's on words the person selected", () => {
		const row = show(message());
		const selection = {
			isCollapsed: false,
			rangeCount: 1,
			getRangeAt: () => ({ getClientRects: () => [{ left: 0, top: 0, right: 100, bottom: 20 }] }),
			toString: () => "release",
			removeAllRanges: vi.fn(),
		};
		const read = vi.spyOn(document, "getSelection").mockReturnValue(selection as unknown as Selection);
		fireEvent.pointerDown(row, { button: 2, clientX: 10, clientY: 10 });
		const kept = fireEvent.contextMenu(row);
		expect(screen.queryByRole("menu")).toBeNull();
		// Not prevented: the system's menu opens.
		expect(kept).toBe(true);
		// Beside them, the message's own menu.
		fireEvent.pointerDown(row, { button: 2, clientX: 300, clientY: 10 });
		fireEvent.contextMenu(row);
		expect(screen.queryByRole("menu")).not.toBeNull();
		expect(selection.removeAllRanges).not.toHaveBeenCalled();
		read.mockRestore();
	});

	it("takes away the word the press selected for the system's menu", () => {
		const row = show(message());
		const selection = {
			isCollapsed: true,
			rangeCount: 0,
			toString: () => "",
			removeAllRanges: vi.fn(),
		};
		const read = vi.spyOn(document, "getSelection").mockReturnValue(selection as unknown as Selection);
		fireEvent.pointerDown(row, { button: 2, clientX: 10, clientY: 10 });
		Object.assign(selection, { isCollapsed: false, toString: () => "release" });
		fireEvent.contextMenu(row);
		expect(selection.removeAllRanges).toHaveBeenCalled();
		expect(screen.queryByRole("menu")).not.toBeNull();
		read.mockRestore();
	});

	it("is the system's on a message that offers nothing", () => {
		const row = show(message({ body: "", deletedAtMs: 1 }));
		expect(fireEvent.contextMenu(row)).toBe(true);
		expect(screen.queryByRole("menu")).toBeNull();
	});
});
