import { describe, expect, it } from "vitest";
import { CUT_OFF_MS, givingMessage, keptNote, startSettled } from "./startOutcome";

const held = { conversation: "dm-one", seq: 3 };
const uncertain = (error_code: string | null, updatedAtMs = Date.now()) => ({
	state: "prompt_delivery_uncertain",
	recovery: { kind: "do_not_replay_prompt", error_code },
	updatedAtMs,
});

describe("what a start's answer says of its first message", () => {
	it("names where the message is kept only with a conversation and its number", () => {
		expect(keptNote({ conversation: held })).toEqual(held);
		for (const conversation of [undefined, null, {}, { ...held, conversation: "" }, { ...held, seq: 0 }, { conversation: "dm-one" }])
			expect(keptNote({ conversation })).toBeUndefined();
	});

	it("is being given while no reason is recorded, up to the limit", () => {
		expect(givingMessage(uncertain(null))).toBe(true);
		expect(givingMessage(uncertain(null, Date.now() - CUT_OFF_MS))).toBe(false);
		expect(givingMessage(uncertain("some_code"))).toBe(false);
		expect(givingMessage({ state: "applying" })).toBe(false);
		expect(givingMessage(null)).toBe(false);
	});

	it("settles a start with an outcome whose message a conversation holds", () => {
		expect(startSettled({ receipt: { state: "succeeded" }, conversation: null })).toBe(true);
		expect(startSettled({ receipt: uncertain("some_code"), conversation: held })).toBe(true);
		expect(startSettled({ receipt: uncertain("some_code"), conversation: null })).toBe(false);
		expect(startSettled({ receipt: uncertain(null), conversation: held })).toBe(false);
		expect(startSettled({ receipt: { state: "retry_required" }, conversation: held })).toBe(false);
		expect(startSettled({ receipt: null, conversation: null })).toBe(false);
	});
});
