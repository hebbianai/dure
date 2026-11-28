import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
	ProviderConversationActivity,
	ProviderTranscriptFollowMessage,
} from "@/lib/ipc/conversations";
import {
	appendNewerTranscriptRead,
	followNativeTranscript,
	readFollowedTranscript,
} from "./nativeTranscriptFollow";

/** Where newer records begin in the test's one transcript file. */
const at = (offset: number, file = "file-1") => ({ offset, file });

function read(
	fields: Partial<ProviderConversationActivity> = {},
): ProviderConversationActivity {
	const entries = fields.entries ?? [];
	return {
		schemaVersion: 1,
		provider: "claude",
		conversationId: "conversation-1",
		historyComplete: true,
		finalResponse: null,
		entries,
		size: {
			textBytes: entries.reduce((bytes, entry) => bytes + entry.text.length, 0),
			toolBytes: 0,
		},
		...fields,
	};
}

const call = (
	callId: string,
	afterEntries: number,
	state = "running",
	input: unknown = { file_path: callId },
) => ({ callId, name: "Read", state, afterEntries, input });

describe("appendNewerTranscriptRead", () => {
	const base = read({
		entries: [
			{ role: "user", text: "Fix the bug" },
			{ role: "agent", text: "Reading the code." },
		],
		tools: [call("call-1", 2), call("call-2", 2)],
		olderCursor: 512,
		historyComplete: false,
		newerCursor: at(4096),
	});

	it("joins what was appended after the newest read as one read", () => {
		const joined = appendNewerTranscriptRead(
			base,
			read({
				entries: [{ role: "agent", text: "Found it." }],
				tools: [call("call-3", 1)],
				results: [{ callId: "call-1", state: "completed" }],
				newerCursor: at(6144),
			}),
		);
		expect(joined).toEqual({
			...base,
			entries: [...base.entries, { role: "agent", text: "Found it." }],
			tools: [
				call("call-1", 2, "completed"),
				call("call-2", 2),
				call("call-3", 3),
			],
			newerCursor: at(6144),
			size: {
				textBytes: "Fix the bug".length + "Reading the code.".length + 9,
				toolBytes: 0,
			},
		});
		// Where older records begin and whether the history is whole stay the
		// newest read's.
		expect(joined?.olderCursor).toBe(512);
		expect(joined?.historyComplete).toBe(false);
	});

	it("keeps the newest read itself when nothing was appended", () => {
		expect(
			appendNewerTranscriptRead(base, read({ newerCursor: at(4096) })),
		).toBe(base);
	});

	it("gives a call recorded again its newer state in its place", () => {
		const joined = appendNewerTranscriptRead(
			base,
			read({
				tools: [call("call-2", 0, "failed", { file_path: "b" })],
				newerCursor: at(5000),
			}),
		);
		expect(joined?.tools).toEqual([
			call("call-1", 2),
			call("call-2", 2, "failed", { file_path: "b" }),
		]);
	});

	it("leaves out a malformed result on its own", () => {
		const joined = appendNewerTranscriptRead(
			base,
			read({
				results: [
					{ callId: "call-1", state: "exploded" },
					{ callId: 7, state: "completed" },
					{ callId: "call-2", state: "canceled" },
				],
				newerCursor: at(5000),
			}),
		);
		expect(joined?.tools).toEqual([
			call("call-1", 2),
			call("call-2", 2, "canceled"),
		]);
	});

	it("follows the final answer the newer records leave", () => {
		const answered = read({ ...base, finalResponse: "Done." });
		expect(
			appendNewerTranscriptRead(
				answered,
				read({
					entries: [{ role: "agent", text: "…" }],
					newerCursor: at(5000),
				}),
			)?.finalResponse,
		).toBe("Done.");
		expect(
			appendNewerTranscriptRead(
				answered,
				read({
					entries: [{ role: "user", text: "Next" }],
					newerCursor: at(5000),
				}),
			)?.finalResponse,
		).toBeNull();
		expect(
			appendNewerTranscriptRead(
				answered,
				read({ finalResponse: "Fixed.", newerCursor: at(5000) }),
			)?.finalResponse,
		).toBe("Fixed.");
	});

	it("never joins a read of another file", () => {
		expect(
			appendNewerTranscriptRead(
				read({ newerCursor: at(100) }),
				read({
					entries: [{ role: "agent", text: "elsewhere" }],
					newerCursor: at(160, "file-2"),
				}),
			),
		).toBeUndefined();
	});

	it("counts the joined read in the reader's units", () => {
		const base = read({
			newerCursor: at(100),
			size: { textBytes: 16 * 1024 * 1024 - 2, toolBytes: 0 },
		});
		// Three characters, nine UTF-8 bytes: past the bound in bytes.
		const korean = read({
			entries: [{ role: "agent", text: "한국어" }],
			newerCursor: at(120),
			size: { textBytes: 9, toolBytes: 0 },
		});
		expect(appendNewerTranscriptRead(base, korean)).toBeUndefined();
		const tools = read({
			newerCursor: at(120),
			size: { textBytes: 0, toolBytes: 8 * 1024 * 1024 + 1 },
		});
		expect(
			appendNewerTranscriptRead(read({ newerCursor: at(100) }), tools),
		).toBeUndefined();
		const small = read({
			entries: [{ role: "agent", text: "ok" }],
			newerCursor: at(120),
			size: { textBytes: 2, toolBytes: 30 },
		});
		expect(
			appendNewerTranscriptRead(
				read({ newerCursor: at(100), size: { textBytes: 5, toolBytes: 10 } }),
				small,
			)?.size,
		).toEqual({ textBytes: 7, toolBytes: 40 });
	});

	it("leaves a join past the bounds of one read to a whole read", () => {
		const full = read({
			entries: Array.from({ length: 10_000 }, (_, index) => ({
				role: "agent" as const,
				text: `step ${index}`,
			})),
			newerCursor: at(100),
		});
		expect(
			appendNewerTranscriptRead(
				full,
				read({
					entries: [{ role: "agent", text: "one more" }],
					newerCursor: at(120),
				}),
			),
		).toBeUndefined();
	});

	it("leaves a read that does not reach back to the newest read to a whole read", () => {
		expect(
			appendNewerTranscriptRead(
				base,
				read({ olderCursor: 5000, newerCursor: at(9000) }),
			),
		).toBeUndefined();
		expect(appendNewerTranscriptRead(base, read())).toBeUndefined();
	});
});

describe("readFollowedTranscript", () => {
	const base = read({
		entries: [{ role: "user", text: "Go" }],
		newerCursor: at(100),
	});

	it("reads only what was appended after the newest read", async () => {
		const reader = vi.fn(async () =>
			read({
				entries: [{ role: "agent", text: "On it." }],
				newerCursor: at(180),
			}),
		);
		const next = await readFollowedTranscript(base, reader);
		expect(reader).toHaveBeenCalledExactlyOnceWith(at(100));
		expect(next.entries.map((entry) => entry.text)).toEqual(["Go", "On it."]);
		expect(next.newerCursor).toEqual(at(180));
	});

	it("reads the whole transcript again when the appended read fails or cannot join", async () => {
		const whole = read({ entries: [{ role: "user", text: "Replaced" }] });
		const failing = vi.fn(async (after?: { offset: number; file: string }) => {
			if (after !== undefined) throw new Error("provider transcript changed");
			return whole;
		});
		await expect(readFollowedTranscript(base, failing)).resolves.toBe(whole);
		expect(failing.mock.calls).toEqual([[at(100)], []]);

		const gap = vi.fn(async (after?: { offset: number; file: string }) =>
			after === undefined
				? whole
				: read({ olderCursor: 140, newerCursor: at(900) }),
		);
		await expect(readFollowedTranscript(base, gap)).resolves.toBe(whole);
	});

	it("reads a transcript that names no newer cursor whole", async () => {
		const whole = read({ entries: [{ role: "user", text: "Pi" }] });
		const reader = vi.fn(async () => whole);
		await expect(
			readFollowedTranscript(read({ entries: [] }), reader),
		).resolves.toBe(whole);
		expect(reader).toHaveBeenCalledExactlyOnceWith();
	});
});

describe("followNativeTranscript", () => {
	beforeEach(() => {
		vi.useFakeTimers();
	});
	afterEach(() => {
		vi.useRealTimers();
	});

	function followed() {
		let report: (message: ProviderTranscriptFollowMessage) => void = () => {};
		const unfollow = vi.fn();
		const reads: Array<() => void> = [];
		const read = vi.fn(
			(_whole: boolean) =>
				new Promise<void>((resolve) => reads.push(() => resolve())),
		);
		const end = followNativeTranscript({
			follow: async (onMessage) => {
				report = onMessage;
				return unfollow;
			},
			read,
			intervalMs: 1_000,
			now: () => Date.now(),
		});
		return {
			report: (kind: ProviderTranscriptFollowMessage["kind"]) =>
				report({ kind }),
			finishRead: async () => {
				reads.shift()?.();
				await vi.advanceTimersByTimeAsync(0);
			},
			read,
			unfollow,
			end,
		};
	}

	it("reads once the follow begins, then at most once a second", async () => {
		const follow = followed();
		await vi.advanceTimersByTimeAsync(0);
		expect(follow.read).toHaveBeenCalledTimes(1);
		await follow.finishRead();

		follow.report("changed");
		follow.report("changed");
		await vi.advanceTimersByTimeAsync(999);
		expect(follow.read).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(1);
		expect(follow.read).toHaveBeenCalledTimes(2);
		await follow.finishRead();

		// A quiet second later, a change is read at once.
		await vi.advanceTimersByTimeAsync(5_000);
		follow.report("changed");
		await vi.advanceTimersByTimeAsync(0);
		expect(follow.read).toHaveBeenCalledTimes(3);
		expect(follow.read.mock.calls.map(([whole]) => whole)).toEqual([
			false,
			false,
			false,
		]);
	});

	it("reads a change made during a read after it, and never two at once", async () => {
		const follow = followed();
		await vi.advanceTimersByTimeAsync(0);
		follow.report("changed");
		await vi.advanceTimersByTimeAsync(3_000);
		expect(follow.read).toHaveBeenCalledTimes(1);
		await follow.finishRead();
		expect(follow.read).toHaveBeenCalledTimes(2);
	});

	it("reads a replaced transcript whole, and nothing after it ended", async () => {
		const follow = followed();
		await vi.advanceTimersByTimeAsync(0);
		await follow.finishRead();
		follow.report("replaced");
		await vi.advanceTimersByTimeAsync(1_000);
		expect(follow.read).toHaveBeenLastCalledWith(true);
		await follow.finishRead();

		follow.report("ended");
		follow.report("changed");
		await vi.advanceTimersByTimeAsync(60_000);
		expect(follow.read).toHaveBeenCalledTimes(2);
		expect(follow.unfollow).toHaveBeenCalledTimes(1);
	});

	it("reads nothing without changes, and nothing once ended", async () => {
		const follow = followed();
		await vi.advanceTimersByTimeAsync(0);
		await follow.finishRead();
		await vi.advanceTimersByTimeAsync(60_000);
		expect(follow.read).toHaveBeenCalledTimes(1);

		follow.report("changed");
		follow.end();
		await vi.advanceTimersByTimeAsync(60_000);
		expect(follow.read).toHaveBeenCalledTimes(1);
		expect(follow.unfollow).toHaveBeenCalledTimes(1);
	});

	it("ends a follow that begins after it was ended", async () => {
		const unfollow = vi.fn();
		const read = vi.fn(async () => {});
		let begin: (end: () => void) => void = () => {};
		const end = followNativeTranscript({
			follow: () => new Promise((resolve) => (begin = resolve)),
			read,
		});
		end();
		begin(unfollow);
		await vi.advanceTimersByTimeAsync(0);
		expect(unfollow).toHaveBeenCalledTimes(1);
		expect(read).not.toHaveBeenCalled();
	});

	it("tries a few times to follow a transcript its provider has not written yet", async () => {
		const notWritten = { code: "transcript_follow_not_found", message: "" };
		const read = vi.fn(async () => {});
		const follow = vi.fn(() => Promise.reject(notWritten));
		followNativeTranscript({
			follow,
			read,
			retryWaitsMs: [1_000, 2_000],
		});
		await vi.advanceTimersByTimeAsync(0);
		expect(follow).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(1_000);
		expect(follow).toHaveBeenCalledTimes(2);
		// Each wait is its own; after the last, it gives up.
		await vi.advanceTimersByTimeAsync(1_999);
		expect(follow).toHaveBeenCalledTimes(2);
		await vi.advanceTimersByTimeAsync(1);
		expect(follow).toHaveBeenCalledTimes(3);
		await vi.advanceTimersByTimeAsync(60_000);
		expect(follow).toHaveBeenCalledTimes(3);
		expect(read).not.toHaveBeenCalled();
	});

	it("starts following once the transcript is written", async () => {
		const read = vi.fn(async () => {});
		const follow = vi
			.fn<
				(
					onMessage: (message: ProviderTranscriptFollowMessage) => void,
				) => Promise<() => void>
			>()
			.mockRejectedValueOnce({ code: "transcript_follow_not_found" })
			.mockResolvedValue(() => {});
		followNativeTranscript({ follow, read, retryWaitsMs: [1_000] });
		await vi.advanceTimersByTimeAsync(1_001);
		expect(follow).toHaveBeenCalledTimes(2);
		expect(read).toHaveBeenCalledTimes(1);
	});

	it("does not try again after a refusal that will not clear", async () => {
		for (const code of [
			"transcript_follow_unsupported",
			"transcript_follow_capacity",
			"transcript_follow_failed",
		]) {
			const follow = vi.fn(() => Promise.reject({ code, message: "" }));
			const end = followNativeTranscript({ follow, read: async () => {} });
			await vi.advanceTimersByTimeAsync(60_000);
			expect(follow).toHaveBeenCalledTimes(1);
			end();
		}
	});
});
