import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
	ProviderConversationActivity,
	ProviderTranscriptFollowMessage,
} from "@/lib/ipc/conversations";
import {
	type NativeTranscriptReadIo,
	NativeTranscriptReads,
} from "./nativeTranscriptReads";

const source = { provider: "claude", conversationId: "conversation-1" };

const cursorAt = (offset: number) => ({ offset, file: "file-1" });

function read(texts: string[], offset?: number): ProviderConversationActivity {
	return {
		schemaVersion: 1,
		provider: "claude",
		conversationId: "conversation-1",
		historyComplete: true,
		finalResponse: null,
		entries: texts.map((text) => ({ role: "agent" as const, text })),
		newerCursor: offset === undefined ? undefined : cursorAt(offset),
		size: { textBytes: texts.join("").length, toolBytes: 0 },
	};
}

/** A desktop whose reads answer when the test says. */
function desktop() {
	const answers: Array<{
		after?: { offset: number; file: string };
		answer(value: ProviderConversationActivity): void;
		fail(): void;
	}> = [];
	let report: (message: ProviderTranscriptFollowMessage) => void = () => {};
	const unfollow = vi.fn();
	const io: NativeTranscriptReadIo = {
		read: vi.fn(
			(_source, after) =>
				new Promise<ProviderConversationActivity>((answer, fail) =>
					answers.push({ after, answer, fail: () => fail(new Error("x")) }),
				),
		),
		follow: vi.fn(async (_source, onMessage) => {
			report = onMessage;
			return unfollow;
		}),
	};
	return {
		io,
		reads: new NativeTranscriptReads(io),
		answers,
		report: (kind: ProviderTranscriptFollowMessage["kind"]) => report({ kind }),
		unfollow,
	};
}

const at = (cursor: string) => ({
	source,
	cursor,
	turnCompletedCount: "1",
});

describe("NativeTranscriptReads", () => {
	beforeEach(() => {
		vi.useFakeTimers();
	});
	afterEach(() => {
		vi.useRealTimers();
	});

	it("reads one conversation once per cursor however many surfaces show it", async () => {
		const { io, reads, answers } = desktop();
		const pane = reads.retain("owner");
		const column = reads.retain("owner");
		reads.readAt("owner", at("c1"));
		reads.readAt("owner", at("c1"));
		expect(io.read).toHaveBeenCalledTimes(1);
		answers[0]?.answer(read(["one"], 10));
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.snapshot("owner")?.transcript.entries).toHaveLength(1);
		expect(reads.snapshot("owner")?.cursor).toBe("c1");
		reads.readAt("owner", at("c1"));
		expect(io.read).toHaveBeenCalledTimes(1);

		// The read stays while any surface shows the conversation.
		pane();
		expect(reads.snapshot("owner")).toBeDefined();
		column();
		expect(reads.snapshot("owner")).toBeUndefined();
	});

	it("drops a read for an older cursor that answers late", async () => {
		const { reads, answers } = desktop();
		reads.retain("owner");
		reads.readAt("owner", at("c1"));
		reads.readAt("owner", at("c2"));
		answers[1]?.answer(read(["newer"], 20));
		answers[0]?.answer(read(["older"], 10));
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.snapshot("owner")?.cursor).toBe("c2");
		expect(reads.snapshot("owner")?.transcript.entries[0]?.text).toBe("newer");
	});

	it("keeps the last idle read when work starts and stops before the first read answers", async () => {
		const { reads, answers } = desktop();
		reads.retain("owner");
		// A canceled turn can leave the Host's completion count unchanged.
		reads.readAt("owner", at("idle"));
		reads.readAt("owner", at("working"));
		reads.readAt("owner", at("idle"));
		answers[0]?.answer(read(["before"], 10));
		answers[1]?.answer(read(["before", "during"], 20));
		answers[2]?.answer(read(["before", "during", "after"], 30));
		await vi.advanceTimersByTimeAsync(0);
		expect(
			reads.snapshot("owner")?.transcript.entries.map((entry) => entry.text),
		).toEqual(["before", "during", "after"]);
	});

	it("refreshes a cached idle transcript after work stops at the same count", async () => {
		const { reads, answers } = desktop();
		reads.retain("owner");
		reads.readAt("owner", at("idle"));
		answers[0]?.answer(read(["before"], 10));
		await vi.advanceTimersByTimeAsync(0);
		reads.readAt("owner", at("working"));
		reads.readAt("owner", at("idle"));
		answers[1]?.fail();
		answers[2]?.answer(read(["before", "during", "after"], 30));
		await vi.advanceTimersByTimeAsync(0);
		expect(
			reads.snapshot("owner")?.transcript.entries.map((entry) => entry.text),
		).toEqual(["before", "during", "after"]);
		expect(reads.readFailure("owner")).toBeUndefined();
	});

	it("reads again at the same cursor once work began while no view was reading", async () => {
		const { io, reads, answers } = desktop();
		reads.retain("owner");
		reads.readAt("owner", at("idle"));
		answers[0]?.answer(read(["before"], 10));
		await vi.advanceTimersByTimeAsync(0);
		reads.readAt("owner", at("idle"));
		expect(io.read).toHaveBeenCalledTimes(1);
		reads.workBegan("owner");
		reads.readAt("owner", at("idle"));
		answers[1]?.answer(read(["before", "after"], 20));
		await vi.advanceTimersByTimeAsync(0);
		expect(
			reads.snapshot("owner")?.transcript.entries.map((entry) => entry.text),
		).toEqual(["before", "after"]);
		reads.readAt("owner", at("idle"));
		expect(io.read).toHaveBeenCalledTimes(2);
	});

	it("reports a failed read until one succeeds", async () => {
		const { reads, answers } = desktop();
		reads.retain("owner");
		reads.readAt("owner", at("c1"));
		answers[0]?.fail();
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.readFailure("owner")).toBe("unreadable");
		reads.readAt("owner", at("c2"));
		answers[1]?.answer(read(["one"], 10));
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.readFailure("owner")).toBeUndefined();
	});

	it("marks each read that failed by its cursor, another mark for each, and none once one succeeds", async () => {
		const { reads, answers } = desktop();
		reads.retain("owner");
		expect(reads.failedRead("owner")).toBeUndefined();
		reads.readAt("owner", at("c1"));
		answers[0]?.fail();
		await vi.advanceTimersByTimeAsync(0);
		const first = reads.failedRead("owner");
		expect(first).toEqual({ cursor: "c1" });
		// The same cursor asked again fails again: it is another read.
		reads.readAt("owner", at("c1"));
		answers[1]?.fail();
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.failedRead("owner")).toEqual({ cursor: "c1" });
		expect(reads.failedRead("owner")).not.toBe(first);
		reads.readAt("owner", at("c2"));
		answers[2]?.answer(read(["one"]));
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.failedRead("owner")).toBeUndefined();
	});

	it("follows once while any view follows, and appends what was written", async () => {
		const { io, reads, answers, report, unfollow } = desktop();
		reads.retain("owner");
		reads.readAt("owner", at("c1"));
		answers[0]?.answer(read(["one"], 10));
		await vi.advanceTimersByTimeAsync(0);

		const pane = reads.follow("owner", source);
		const column = reads.follow("owner", source);
		await vi.advanceTimersByTimeAsync(0);
		expect(io.follow).toHaveBeenCalledTimes(1);
		// The follow's first read continues the newest read.
		expect(answers[1]?.after).toEqual(cursorAt(10));
		answers[1]?.answer(read(["two"], 20));
		await vi.advanceTimersByTimeAsync(0);
		expect(
			reads.snapshot("owner")?.transcript.entries.map((entry) => entry.text),
		).toEqual(["one", "two"]);
		expect(reads.snapshot("owner")?.cursor).toBe("c1");

		report("changed");
		await vi.advanceTimersByTimeAsync(1_000);
		expect(answers[2]?.after).toEqual(cursorAt(20));

		pane();
		expect(unfollow).not.toHaveBeenCalled();
		column();
		expect(unfollow).toHaveBeenCalledTimes(1);
	});

	it("reads a new conversation whole once its transcript is written", async () => {
		const { reads, answers } = desktop();
		reads.retain("owner");
		reads.readAt("owner", at("c1"));
		answers[0]?.fail();
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.snapshot("owner")).toBeUndefined();

		reads.follow("owner", source);
		await vi.advanceTimersByTimeAsync(0);
		expect(answers[1]?.after).toBeUndefined();
		answers[1]?.answer(read(["first"], 10));
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.snapshot("owner")?.cursor).toBe("c1");
		expect(reads.readFailure("owner")).toBeUndefined();
	});

	it("keeps the rows a follow joined when a whole read lands behind them", async () => {
		const { reads, answers } = desktop();
		reads.retain("owner");
		reads.readAt("owner", at("c1"));
		answers[0]?.answer(read(["one"], 10));
		await vi.advanceTimersByTimeAsync(0);
		reads.follow("owner", source);
		await vi.advanceTimersByTimeAsync(0);
		// The turn ends while the follow's read is on its way.
		reads.readAt("owner", at("c2"));
		answers[1]?.answer(read(["two"], 20));
		await vi.advanceTimersByTimeAsync(0);
		answers[2]?.answer(read(["one"], 10));
		await vi.advanceTimersByTimeAsync(0);
		expect(reads.snapshot("owner")?.cursor).toBe("c2");
		expect(
			reads.snapshot("owner")?.transcript.entries.map((entry) => entry.text),
		).toEqual(["one", "two"]);
	});

	it("starts a new follow after one ended on its own", async () => {
		const { io, reads, report } = desktop();
		reads.retain("owner");
		const first = reads.follow("owner", source);
		await vi.advanceTimersByTimeAsync(0);
		report("ended");
		first();
		reads.follow("owner", source);
		await vi.advanceTimersByTimeAsync(0);
		expect(io.follow).toHaveBeenCalledTimes(2);
	});

	it("ends the follow when the last surface lets the conversation go", async () => {
		const { reads, unfollow } = desktop();
		const release = reads.retain("owner");
		reads.follow("owner", source);
		await vi.advanceTimersByTimeAsync(0);
		release();
		expect(unfollow).toHaveBeenCalledTimes(1);
		// A conversation nobody shows is neither read nor followed.
		reads.readAt("owner", at("c1"));
		expect(reads.snapshot("owner")).toBeUndefined();
	});
});
