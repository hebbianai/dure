import { expect, it } from "vitest";
import { parseTerminalTurnFailure, terminalTurnFailure } from "@/lib/agents/terminalTurnFailure";

const failed = { lifecycle: "running", attention: "error", turnFailure: "rate_limit" } as const;

it("reads why a terminal agent's turn failed only beside that error", () => {
	expect(parseTerminalTurnFailure(failed)).toBe("rate_limit");
	for (const runtime of [
		{ ...failed, attention: "none" },
		{ ...failed, lifecycle: "exited" },
		{ ...failed, turnFailure: "a_later_reason" },
		{ ...failed, turnFailure: undefined },
	]) {
		expect(parseTerminalTurnFailure(runtime)).toBeUndefined();
	}
});

it("reads the Host's error episode as a failed turn, where the Host says why and since when", () => {
	const runtime = { ...failed, attentionId: "attention-1", attentionSinceUnixMs: 5 };
	expect(terminalTurnFailure(runtime)).toEqual({ itemId: "attention-1", createdAtMs: 5, reason: "rate_limit" });
	expect(terminalTurnFailure({ ...runtime, turnFailure: undefined })).toBeUndefined();
	expect(terminalTurnFailure({ ...runtime, attentionSinceUnixMs: undefined })).toBeUndefined();
	expect(terminalTurnFailure(undefined)).toBeUndefined();
});

it("reads Claude's open limit dialog as a usage limit only when the backend's limitsReached matches that episode (#4592)", () => {
	const dialog = {
		lifecycle: "running",
		terminalEpoch: "epoch-1",
		attention: "input_required",
		attentionId: "dialog-1",
		attentionSinceUnixMs: 42,
		inputReason: "terminal_dialog",
	} as const;
	const limit = { terminalEpoch: "epoch-1", attentionId: "dialog-1" };
	expect(terminalTurnFailure(dialog, limit)).toEqual({
		itemId: "dialog-1",
		createdAtMs: 42,
		reason: "usage_limit",
	});
	// Missing, mismatched, non-dialog, or undated episodes never read as a limit.
	for (const [candidate, reached] of [
		[dialog, undefined],
		[dialog, { terminalEpoch: "epoch-2", attentionId: "dialog-1" }],
		[dialog, { terminalEpoch: "epoch-1", attentionId: "dialog-2" }],
		[{ ...dialog, inputReason: undefined }, limit],
		[{ ...dialog, attention: "approval_required" }, limit],
		[{ ...dialog, lifecycle: "exited" }, limit],
		[{ ...dialog, attentionSinceUnixMs: undefined }, limit],
	] as const) {
		expect(terminalTurnFailure(candidate, reached)).toBeUndefined();
	}
});
