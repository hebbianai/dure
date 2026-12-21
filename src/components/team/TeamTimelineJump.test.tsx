// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { JUMP_MARK_MS, TeamTimeline } from "@/components/team/TeamTimeline";
import { CHOICE_WAITS_MS, useChannelsView } from "@/lib/team/channelsViewStore";
import { conversationKey, type TeamMessage } from "@/lib/team/teamModel";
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

const C = conversationKey("o", "c");
const OTHER = conversationKey("o", "other");
const rows: TimelineRow[] = [1, 2, 3].map((seq) => ({
	kind: "message",
	key: `message:${seq}`,
	message: { id: `c:${seq}`, seq, author: "theo", createdAtMs: seq } as TeamMessage,
	grouped: false,
}));

function show() {
	const source = { snapshot: {}, actions: {} } as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
	render(
		<TeamChannelsProvider source={source}>
			<TeamTimeline conversation={C} rows={rows} granted={[]} inThread={false} onOpenThread={() => {}} />
		</TeamChannelsProvider>,
	);
}
/** Whether the message `seq` is marked as the one the person went to. */
const marked = (seq: number) => screen.getByText(`message ${seq}`).parentElement?.dataset.highlighted === "true";
const goTo = (conversation: typeof C, seq: number) => act(() => useChannelsView.getState().goToMessage(conversation, seq));

beforeEach(() => {
	vi.useFakeTimers();
	asked.rows = [];
	useChannelsView.setState({ messageJump: null });
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("going to a message of a conversation", () => {
	it("brings its row on screen once and marks it for a moment", () => {
		show();
		expect(asked.rows.every((row) => row === undefined)).toBe(true);
		goTo(C, 2);
		expect(asked.rows.filter(Boolean).map((row) => row?.key)).toEqual(["message:2"]);
		expect([marked(1), marked(2), marked(3)]).toEqual([false, true, false]);
		// The keyboard goes on from the message.
		expect(document.activeElement).toBe(screen.getByText("message 2").parentElement);
		// The request is done with: nothing asks for the row again.
		expect(useChannelsView.getState().messageJump).toBeNull();

		act(() => void vi.advanceTimersByTime(JUMP_MARK_MS - 1));
		expect(marked(2)).toBe(true);
		act(() => void vi.advanceTimersByTime(1));
		expect(marked(2)).toBe(false);
		// Focus stays where the person went.
		expect(document.activeElement).toBe(screen.getByText("message 2").parentElement);
	});

	it("goes to the same message again, and to another while one is marked", () => {
		show();
		goTo(C, 2);
		goTo(C, 2);
		goTo(C, 3);
		const shown = asked.rows.filter(Boolean);
		expect(shown.map((row) => row?.key)).toEqual(["message:2", "message:2", "message:3"]);
		expect(new Set(shown.map((row) => row?.token)).size).toBe(3);
		expect([marked(2), marked(3)]).toEqual([false, true]);
	});

	it("leaves alone a request for another conversation or for a message it does not hold", () => {
		show();
		goTo(OTHER, 2);
		goTo(C, 99);
		expect(asked.rows.every((row) => row === undefined)).toBe(true);
		expect([marked(1), marked(2), marked(3)]).toEqual([false, false, false]);
		// It waits for a timeline that holds it, as long as a choice does.
		expect(useChannelsView.getState().messageJump).toMatchObject({ conversation: C, seq: 99 });
		act(() => void vi.advanceTimersByTime(CHOICE_WAITS_MS));
		expect(useChannelsView.getState().messageJump).toBeNull();
	});
});
