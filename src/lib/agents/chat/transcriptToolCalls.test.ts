import { describe, expect, it } from "vitest";
import {
	joinedTranscriptToolCalls,
	nativeTranscriptToolCalls,
	shownToolCallState,
} from "@/lib/agents/chat/transcriptToolCalls";

const call = (
	afterEntries: number,
	callId: string,
	name: string,
	state: string,
	input: unknown = null,
) => ({ afterEntries, callId, name, state, input });

describe("transcript tool calls", () => {
	it("leaves out a malformed, repeated or out-of-range call on its own", () => {
		const long = "x".repeat(257);
		expect(
			nativeTranscriptToolCalls(
				[
					call(2, "late", "Bash", "completed"),
					call(0, "early", "Read", "completed", { path: "a" }),
					call(-1, "negative", "Bash", "completed"),
					call(6, "past-the-end", "Bash", "completed"),
					call(1.5, "fraction", "Bash", "completed"),
					call(1, "", "Bash", "completed"),
					call(1, "long-name", long, "completed"),
					call(1, "unknown-state", "Bash", "paused"),
					call(3, "late", "Read", "failed"),
					null,
					"call",
					{
						afterEntries: 1,
						callId: "no-input",
						name: "Glob",
						state: "running",
					},
				],
				5,
			),
		).toEqual([
			call(0, "early", "Read", "completed", { path: "a" }),
			call(1, "no-input", "Glob", "running"),
			call(2, "late", "Bash", "completed"),
		]);
		expect(nativeTranscriptToolCalls(undefined, 5)).toEqual([]);
		expect(nativeTranscriptToolCalls({ length: 1 }, 5)).toEqual([]);
	});

	it("joins a read after another: its calls follow the earlier messages, and its results end earlier calls", () => {
		expect(
			joinedTranscriptToolCalls([
				{
					entryCount: 2,
					tools: [
						call(1, "read", "Read", "completed"),
						call(2, "test", "Bash", "running"),
					],
				},
				{
					entryCount: 1,
					tools: [
						call(0, "edit", "Edit", "running"),
						call(1, "again", "Bash", "completed"),
					],
					results: [
						{ callId: "test", state: "failed" },
						{ callId: "unknown", state: "completed" },
						{ callId: "edit", state: "bogus" },
					],
				},
			]),
		).toEqual([
			call(1, "read", "Read", "completed"),
			call(2, "test", "Bash", "failed"),
			call(2, "edit", "Edit", "running"),
			call(3, "again", "Bash", "completed"),
		]);
	});

	it("keeps a call a later read records again in its place, with the newer state", () => {
		expect(
			joinedTranscriptToolCalls([
				{ entryCount: 1, tools: [call(1, "test", "Bash", "running")] },
				{ entryCount: 1, tools: [call(0, "test", "Bash", "completed")] },
			]),
		).toEqual([call(1, "test", "Bash", "completed")]);
	});

	it("shows a call without a result as running in the newest turn only", () => {
		expect(shownToolCallState({ afterEntries: 2, state: "running" }, 3)).toBe(
			"canceled",
		);
		expect(shownToolCallState({ afterEntries: 3, state: "running" }, 3)).toBe(
			"running",
		);
		expect(shownToolCallState({ afterEntries: 0, state: "failed" }, 3)).toBe(
			"failed",
		);
	});
});
