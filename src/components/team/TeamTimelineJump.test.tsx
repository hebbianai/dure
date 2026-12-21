// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { JUMP_MARK_MS, TeamTimeline } from "@/components/team/TeamTimeline";
import { t } from "@/lib/i18n";
import { CHOICE_WAITS_MS, useChannelsView } from "@/lib/team/channelsViewStore";
import { conversationKey, type TeamMessage, type TeamOutcome } from "@/lib/team/teamModel";
import { noticeKey } from "@/lib/team/teamNotices";
import type { TimelineRow } from "@/lib/team/timelineRows";

// The rows in order, a message as its number; the row asked for is kept.
const asked = vi.hoisted(() => ({ rows: [] as ({ key: string; token: number } | undefined)[] }));
vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({
		items,
		showRow,
	}: {
		items: { key: string; content: ReactNode }[];
		showRow?: { key: string; token: number };
	}) => {
		asked.rows.push(showRow);
		return items.map((item) => <div key={item.key}>{item.content}</div>);
	},
}));
vi.mock("@/components/team/TeamMessageRow", () => ({
	TeamMessageRow: ({ message }: { message: TeamMessage }) => <p>{`message ${message.seq}`}</p>,
}));
const toast = vi.hoisted(() => ({ showToast: vi.fn(), showErrorToast: vi.fn() }));
vi.mock("@/lib/toast", () => toast);

const C = conversationKey("o", "c");
const OTHER = conversationKey("o", "other");
type Earlier = TeamOutcome<{ came: boolean }>;
/** Each read of earlier messages asked for, to be answered by the test. */
let reads: ((outcome: Earlier) => void)[] = [];
const showEarlier = vi.fn(() => new Promise<Earlier>((resolve) => reads.push(resolve)));
const CAME: Earlier = { taken: true, came: true };
/** What the view may ask stays the same object, as a source's does. */
const ACTIONS = { showEarlier };

/** The conversation's messages from `from` to `to`, as its rows. */
function held(from: number, to: number): TimelineRow[] {
	return Array.from({ length: to - from + 1 }, (_, index) => {
		const seq = from + index;
		return {
			kind: "message",
			key: `message:${seq}`,
			message: { id: `c:${seq}`, seq, author: "theo", createdAtMs: seq } as TeamMessage,
			grouped: false,
		};
	});
}

/** The timeline over `rows`: `earlier` when the host has messages before
 * them, `replies` the replies the conversation holds for its threads. */
function timeline(rows: TimelineRow[], { earlier = false, inThread = false, replies = [] as number[] } = {}) {
	const messages = [
		...rows.flatMap((row) => (row.kind === "message" ? [row.message] : [])),
		...replies.map((seq) => ({ seq, threadRoot: 1 })),
	];
	const source = {
		snapshot: { messages: new Map([[C, messages]]), earlier: new Set(earlier ? [C] : []) },
		actions: ACTIONS,
	} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
	return (
		<TeamChannelsProvider source={source}>
			<TeamTimeline conversation={C} rows={rows} granted={[]} inThread={inThread} onOpenThread={() => {}} />
		</TeamChannelsProvider>
	);
}
/** Whether the message `seq` is marked as the one the person went to. */
const marked = (seq: number) => screen.getByText(`message ${seq}`).parentElement?.dataset.highlighted === "true";
const goTo = (conversation: typeof C, seq: number) =>
	act(async () => useChannelsView.getState().goToMessage(conversation, seq));
const shown = () => asked.rows.filter(Boolean).map((row) => row?.key);
const waiting = () => useChannelsView.getState().messageJump;

beforeEach(() => {
	vi.useFakeTimers();
	asked.rows = [];
	reads = [];
	useChannelsView.setState({ messageJump: null });
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	vi.useRealTimers();
});

describe("going to a message of a conversation", () => {
	it("brings its row on screen once and marks it for a moment", async () => {
		render(timeline(held(1, 3)));
		expect(shown()).toEqual([]);
		await goTo(C, 2);
		expect(shown()).toEqual(["message:2"]);
		expect([marked(1), marked(2), marked(3)]).toEqual([false, true, false]);
		// The keyboard goes on from the message.
		expect(document.activeElement).toBe(screen.getByText("message 2").parentElement);
		// The request is taken: nothing asks for the row again.
		expect(waiting()).toBeNull();

		act(() => void vi.advanceTimersByTime(JUMP_MARK_MS - 1));
		expect(marked(2)).toBe(true);
		act(() => void vi.advanceTimersByTime(1));
		expect(marked(2)).toBe(false);
		// Focus stays where the person went.
		expect(document.activeElement).toBe(screen.getByText("message 2").parentElement);
		expect(showEarlier).not.toHaveBeenCalled();
		expect(toast.showToast).not.toHaveBeenCalled();
	});

	it("leaves the focus where it is for someone who is writing, and marks the message all the same", async () => {
		render(
			<>
				<textarea aria-label="box" />
				{timeline(held(1, 3))}
			</>,
		);
		const box = screen.getByRole("textbox", { name: "box" });
		box.focus();
		await act(async () => useChannelsView.getState().goToMessage(C, 2, { focusStays: true }));
		expect(shown()).toEqual(["message:2"]);
		expect(marked(2)).toBe(true);
		expect(document.activeElement).toBe(box);
		// The next one asked for the usual way takes the focus.
		await goTo(C, 3);
		expect(document.activeElement).toBe(screen.getByText("message 3").parentElement);
	});

	it("goes to the same message again, and to another while one is marked", async () => {
		render(timeline(held(1, 3)));
		await goTo(C, 2);
		await goTo(C, 2);
		await goTo(C, 3);
		expect(shown()).toEqual(["message:2", "message:2", "message:3"]);
		expect(new Set(asked.rows.filter(Boolean).map((row) => row?.token)).size).toBe(3);
		expect([marked(2), marked(3)]).toEqual([false, true]);
	});

	it("reads the earlier messages, a page after a page, until the one asked for is there", async () => {
		const view = render(timeline(held(51, 60), { earlier: true }));
		await goTo(C, 7);
		expect(showEarlier).toHaveBeenCalledExactlyOnceWith(C);
		expect(shown()).toEqual([]);
		// The timeline sees it through: it waits for no longer than the reads take.
		expect(waiting()).toBeNull();
		act(() => void vi.advanceTimersByTime(CHOICE_WAITS_MS));
		// A message that arrives meanwhile asks for no page.
		view.rerender(timeline(held(51, 61), { earlier: true }));
		expect(showEarlier).toHaveBeenCalledTimes(1);
		// The first page does not reach it: the one before is read.
		view.rerender(timeline(held(26, 61), { earlier: true }));
		await act(async () => reads[0](CAME));
		expect(showEarlier).toHaveBeenCalledTimes(2);
		expect(shown()).toEqual([]);
		view.rerender(timeline(held(1, 61)));
		await act(async () => reads[1](CAME));
		expect(showEarlier).toHaveBeenCalledTimes(2);
		expect(shown()).toEqual(["message:7"]);
		expect(marked(7)).toBe(true);
		expect(document.activeElement).toBe(screen.getByText("message 7").parentElement);
		expect(toast.showToast).not.toHaveBeenCalled();
	});

	it("says that a message the conversation holds no longer is gone", async () => {
		// Among those held it is not, and everything before them is held.
		const view = render(timeline([...held(1, 3), ...held(5, 6)]));
		await goTo(C, 4);
		expect(toast.showToast).toHaveBeenCalledExactlyOnceWith(t("team.message.notHere"));
		expect(waiting()).toBeNull();
		// The last page read does not hold it either.
		view.rerender(timeline(held(51, 60), { earlier: true }));
		await goTo(C, 7);
		view.rerender(timeline(held(8, 60)));
		await act(async () => reads[0](CAME));
		expect(toast.showToast).toHaveBeenCalledTimes(2);
		// Nor does a host that says it has more and gives none.
		view.rerender(timeline(held(51, 60), { earlier: true }));
		await goTo(C, 7);
		await act(async () => reads[1]({ taken: true, came: false }));
		expect(toast.showToast).toHaveBeenCalledTimes(3);
		expect(toast.showToast).toHaveBeenLastCalledWith(t("team.message.notHere"));
		expect(showEarlier).toHaveBeenCalledTimes(2);
		expect(shown()).toEqual([]);
		// Said once: a message that arrives later says nothing again.
		view.rerender(timeline(held(51, 61), { earlier: true }));
		expect(toast.showToast).toHaveBeenCalledTimes(3);
		expect(showEarlier).toHaveBeenCalledTimes(2);
	});

	it("says why when the host gives no page, and asks for no other", async () => {
		const view = render(timeline(held(51, 60), { earlier: true }));
		await goTo(C, 7);
		await act(async () => reads[0]({ taken: false, notice: { reason: "unavailable" } }));
		expect(toast.showToast).toHaveBeenCalledExactlyOnceWith(t(noticeKey("unavailable")));
		view.rerender(timeline(held(51, 61), { earlier: true }));
		expect(showEarlier).toHaveBeenCalledTimes(1);
		expect(shown()).toEqual([]);
	});

	it("goes to the message asked for last when another is asked for while a page is read", async () => {
		const view = render(timeline(held(51, 60), { earlier: true }));
		await goTo(C, 7);
		await goTo(C, 30);
		view.rerender(timeline(held(26, 60), { earlier: true }));
		await act(async () => reads[0](CAME));
		expect(shown()).toEqual(["message:30"]);
		expect(marked(30)).toBe(true);
		expect(toast.showToast).not.toHaveBeenCalled();
	});

	it("leaves alone a request for another conversation, and one made before any message is held", async () => {
		const view = render(timeline(held(1, 3)));
		await goTo(OTHER, 2);
		expect(waiting()).toMatchObject({ conversation: OTHER, seq: 2 });
		// The conversation is still being read: nothing is known of its messages.
		view.rerender(timeline([], { earlier: true }));
		await goTo(C, 2);
		expect(waiting()).toMatchObject({ conversation: C, seq: 2 });
		expect(showEarlier).not.toHaveBeenCalled();
		expect(toast.showToast).not.toHaveBeenCalled();
		// Its messages come: it is gone to.
		await act(async () => view.rerender(timeline(held(1, 3))));
		expect(shown()).toEqual(["message:2"]);
		// One whose messages never come waits as long as a choice does.
		view.rerender(timeline([]));
		await goTo(C, 2);
		act(() => void vi.advanceTimersByTime(CHOICE_WAITS_MS));
		expect(waiting()).toBeNull();
	});

	it("leaves a thread's reply to its thread, which goes to it once it holds it", async () => {
		// The conversation holds it as a reply: no page is read, nothing is said.
		render(timeline(held(51, 60), { earlier: true, replies: [55.5] }));
		await goTo(C, 55.5);
		expect(waiting()).toMatchObject({ seq: 55.5 });
		cleanup();
		// A thread takes only a message among its rows.
		const thread = render(timeline(held(51, 60), { earlier: true, inThread: true }));
		await goTo(C, 7);
		expect(waiting()).toMatchObject({ seq: 7 });
		await goTo(C, 52);
		expect(waiting()).toBeNull();
		expect(shown()).toEqual(["message:52"]);
		thread.unmount();
		expect(showEarlier).not.toHaveBeenCalled();
		expect(toast.showToast).not.toHaveBeenCalled();
	});
});
