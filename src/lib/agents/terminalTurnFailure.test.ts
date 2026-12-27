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
