// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ComponentProps } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamNewerVersion, TeamVersions } from "@/components/team/TeamVersions";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { EarlierVersions } from "@/lib/team/messageVersions";
import { conversationKey, type TeamMessage } from "@/lib/team/teamModel";

const toast = vi.hoisted(() => ({ showToast: vi.fn() }));
vi.mock("@/lib/toast", () => toast);

const KEY = conversationKey("org", "dm");
const version = (seq: number, body: string): TeamMessage => ({
	id: `m${seq}`,
	conversation: "dm",
	seq,
	author: "agent",
	body,
	mentions: [],
	clientId: `c${seq}`,
	createdAtMs: Date.now() - 60_000,
	replies: 0,
});
const TWO: EarlierVersions = { messages: [version(1, "First draft."), version(2, "Wider columns.")], partial: false };

const showEarlier = vi.fn();
const fold = (versions: EarlierVersions, { asked, earlier = false }: { asked?: number; earlier?: boolean } = {}) => {
	const source = {
		snapshot: { viewer: "me", directory: new Map(), earlier: new Set(earlier ? [KEY] : []) },
		actions: { showEarlier },
	} as unknown as ComponentProps<typeof TeamChannelsProvider>["source"];
	return (
		<TeamChannelsProvider source={source}>
			<TeamVersions conversation={KEY} versions={versions} asked={asked} />
		</TeamChannelsProvider>
	);
};

beforeEach(() => {
	showEarlier.mockReset();
	toast.showToast.mockReset();
});
afterEach(cleanup);

describe("the earlier versions under a message", () => {
	it("are one closed line, and open on each one's words", async () => {
		render(fold(TWO));
		expect(screen.queryByText("First draft.")).toBeNull();
		fireEvent.click(screen.getByText(t("team.versions", { count: 2 })));
		expect(await screen.findByText("First draft.")).toBeTruthy();
		expect(screen.getByText("Wider columns.")).toBeTruthy();
		expect(showEarlier).not.toHaveBeenCalled();
	});

	it("open on the one the person went to", () => {
		const { rerender } = render(fold(TWO, { asked: 9 }));
		expect(screen.queryByText("First draft.")).toBeNull();
		rerender(fold(TWO, { asked: 1 }));
		expect(screen.getByText("First draft.")).toBeTruthy();
	});

	it("read the ones before the first message held once opened, and give no number until then", async () => {
		showEarlier.mockResolvedValueOnce({ taken: true, came: true }).mockResolvedValue({ taken: true, came: false });
		const { rerender } = render(fold({ messages: [], partial: true }, { earlier: true }));
		expect(showEarlier).not.toHaveBeenCalled();
		fireEvent.click(screen.getByText(t("team.versions.some")));
		await waitFor(() => expect(showEarlier).toHaveBeenCalledTimes(2));
		rerender(fold({ messages: [version(1, "First draft.")], partial: false }, { earlier: true }));
		expect(screen.getByText(t("team.versions.one"))).toBeTruthy();
		expect(screen.getByText("First draft.")).toBeTruthy();
	});

	it("take the person to the one that stays when none of those read is folded, or say they are gone", async () => {
		// The page is on its way until the messages change.
		showEarlier.mockReturnValue(new Promise(() => {}));
		const { rerender } = render(fold({ messages: [], partial: true }, { earlier: true }));
		fireEvent.click(screen.getByText(t("team.versions.some")));
		await waitFor(() => expect(showEarlier).toHaveBeenCalled());
		rerender(fold({ messages: [], partial: false, stays: 1 }));
		await waitFor(() => expect(useChannelsView.getState().messageJump).toMatchObject({ conversation: KEY, seq: 1 }));
		rerender(fold({ messages: [], partial: true }, { earlier: true }));
		showEarlier.mockClear();
		fireEvent.click(screen.getByText(t("team.versions.some")));
		await waitFor(() => expect(showEarlier).toHaveBeenCalled());
		rerender(fold({ messages: [], partial: false }));
		await waitFor(() => expect(toast.showToast).toHaveBeenCalledWith(t("team.message.notHere")));
	});

	it("stay open with the ones held when older ones can't be read", async () => {
		showEarlier.mockResolvedValue({ taken: false, notice: { reason: "unreachable" } });
		render(fold({ messages: [version(7, "Wider columns.")], partial: true }, { earlier: true }));
		fireEvent.click(screen.getByText(t("team.versions.some")));
		await waitFor(() => expect(toast.showToast).toHaveBeenCalledOnce());
		expect(screen.getByText("Wider columns.")).toBeTruthy();
		expect(showEarlier).toHaveBeenCalledOnce();
	});

	it("show no line when none is left to read", () => {
		const { container } = render(fold({ messages: [], partial: true }));
		expect(container.textContent).toBe("");
	});

	it("go to the newest from one that stays", () => {
		render(<TeamNewerVersion conversation={KEY} seq={7} />);
		fireEvent.click(screen.getByText(t("team.versions.newer")));
		expect(useChannelsView.getState().messageJump).toMatchObject({ conversation: KEY, seq: 7 });
	});
});
