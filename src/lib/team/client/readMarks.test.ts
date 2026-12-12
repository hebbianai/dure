import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TeamRefused, TeamReply } from "@/lib/team/client/contract";
import {
	createReadMarks,
	type PageVisibility,
} from "@/lib/team/client/readMarks";

const INTERVAL = 3_000;
type Answer = TeamReply | TeamRefused | undefined;

/** Read marks over a stub host that answers each mark as the test says. */
function marks(
	options: { visible?: boolean; answer?: (seq: number) => Answer } = {},
) {
	let visible = options.visible ?? true;
	const listeners = new Set<() => void>();
	const visibility: PageVisibility = {
		visible: () => visible,
		onChange(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};
	const sent: [string, number][] = [];
	const shown: [string, number][] = [];
	const refused: string[] = [];
	const answer = options.answer ?? (() => ({ reply: "done" }) as const);
	const read = createReadMarks({
		send: async (_organization, conversation, seq) => {
			sent.push([conversation, seq]);
			return answer(seq);
		},
		show: (_organization, conversation, seq) => shown.push([conversation, seq]),
		refused: (organization) => refused.push(organization),
		visibility,
		intervalMs: INTERVAL,
		maxRetryMs: 4 * INTERVAL,
	});
	read.start();
	return {
		read,
		sent,
		shown,
		refused,
		setVisible(next: boolean) {
			visible = next;
			for (const listener of listeners) listener();
		},
	};
}

beforeEach(() => {
	vi.useFakeTimers();
});
afterEach(() => {
	vi.useRealTimers();
});

describe("read marks", () => {
	it("sends a conversation's first mark at once and gathers the rest into one per interval, the newest place", async () => {
		const { read, sent, shown } = marks();
		const outcomes = [3, 4, 5].map((seq) => read.mark("o", "c", seq));
		expect(sent).toEqual([["c", 3]]);
		expect(shown).toEqual([
			["c", 3],
			["c", 4],
			["c", 5],
		]);
		// Another conversation's mark is not held behind this one's.
		void read.mark("o", "d", 1);
		expect(sent).toEqual([
			["c", 3],
			["d", 1],
		]);
		await vi.advanceTimersByTimeAsync(INTERVAL - 1);
		expect(sent).toHaveLength(2);
		await vi.advanceTimersByTimeAsync(1);
		expect(sent).toEqual([
			["c", 3],
			["d", 1],
			["c", 5],
		]);
		expect(await Promise.all(outcomes)).toEqual([
			{ taken: true },
			{ taken: true },
			{ taken: true },
		]);
		// Nothing newer, nothing more.
		await vi.advanceTimersByTimeAsync(10 * INTERVAL);
		expect(sent).toHaveLength(3);
	});

	it("waits out the interval after a mark that took long to answer", async () => {
		let answered = () => {};
		const sent: [string, number][] = [];
		const slow = createReadMarks({
			send: (_organization, conversation, seq) => {
				sent.push([conversation, seq]);
				return new Promise<Answer>((resolve) => {
					answered = () => resolve({ reply: "done" });
				});
			},
			show: () => {},
			refused: () => {},
			visibility: { visible: () => true, onChange: () => () => {} },
			intervalMs: INTERVAL,
			maxRetryMs: INTERVAL,
		});
		void slow.mark("o", "c", 1);
		void slow.mark("o", "c", 2);
		await vi.advanceTimersByTimeAsync(INTERVAL / 2);
		answered();
		await vi.advanceTimersByTimeAsync(0);
		expect(sent).toEqual([["c", 1]]);
		await vi.advanceTimersByTimeAsync(INTERVAL / 2);
		expect(sent).toEqual([
			["c", 1],
			["c", 2],
		]);
	});

	it("neither sends nor shows a mark from a hidden window, and does both when it shows again", async () => {
		const { read, sent, shown, setVisible } = marks({ visible: false });
		const outcome = read.mark("o", "c", 3);
		void read.mark("o", "c", 4);
		await vi.advanceTimersByTimeAsync(10 * INTERVAL);
		expect(sent).toEqual([]);
		expect(shown).toEqual([]);
		setVisible(true);
		expect(shown).toEqual([["c", 4]]);
		expect(sent).toEqual([["c", 4]]);
		expect(await outcome).toEqual({ taken: true });
	});

	it("holds a gathered mark while the window is hidden", async () => {
		const { read, sent, setVisible } = marks();
		void read.mark("o", "c", 3);
		void read.mark("o", "c", 4);
		setVisible(false);
		await vi.advanceTimersByTimeAsync(10 * INTERVAL);
		expect(sent).toEqual([["c", 3]]);
		setVisible(true);
		expect(sent).toEqual([
			["c", 3],
			["c", 4],
		]);
	});

	it("tries a mark the host did not get again, later each time, with the newest place", async () => {
		let reachable = false;
		const { read, sent } = marks({
			answer: () => (reachable ? { reply: "done" } : undefined),
		});
		const outcome = read.mark("o", "c", 3);
		await vi.advanceTimersByTimeAsync(0);
		void read.mark("o", "c", 4);
		await vi.advanceTimersByTimeAsync(2 * INTERVAL - 1);
		expect(sent).toEqual([["c", 3]]);
		await vi.advanceTimersByTimeAsync(1);
		expect(sent).toEqual([
			["c", 3],
			["c", 4],
		]);
		reachable = true;
		await vi.advanceTimersByTimeAsync(4 * INTERVAL);
		expect(sent).toEqual([
			["c", 3],
			["c", 4],
			["c", 4],
		]);
		expect(await outcome).toEqual({ taken: true });
	});

	it("gives up what a refused mark showed, and asks for the list again", async () => {
		const { read, refused } = marks({
			answer: () => ({ refused: { reason: "not_a_member" } }),
		});
		const outcome = read.mark("o", "c", 3);
		expect(read.shown("o")).toEqual([["c", 3]]);
		expect(await outcome).toEqual({
			taken: false,
			notice: { reason: "not_a_member" },
		});
		expect(read.shown("o")).toEqual([]);
		expect(refused).toEqual(["o"]);
	});

	it("keeps each place shown read, by organization, to hold over answers from before", async () => {
		const { read } = marks();
		void read.mark("o", "c", 3);
		void read.mark("o", "c", 5);
		void read.mark("p", "c", 9);
		expect(read.shown("o")).toEqual([["c", 5]]);
		expect(read.shown("p")).toEqual([["c", 9]]);
	});

	it("settles a place already sent at once, without another call", async () => {
		const { read, sent } = marks();
		await read.mark("o", "c", 5);
		expect(await read.mark("o", "c", 4)).toEqual({ taken: true });
		expect(sent).toEqual([["c", 5]]);
	});

	it("sends nothing more once stopped, and settles what waited as not reached", async () => {
		const { read, sent } = marks();
		void read.mark("o", "c", 3);
		const waiting = read.mark("o", "c", 4);
		read.stop();
		expect(await waiting).toEqual({
			taken: false,
			notice: { reason: "unavailable" },
		});
		await vi.advanceTimersByTimeAsync(10 * INTERVAL);
		expect(sent).toEqual([["c", 3]]);
		expect(read.shown("o")).toEqual([]);
	});
});
