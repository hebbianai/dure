import { describe, expect, it } from "vitest";
import {
	askedFor,
	finishUpText,
	normalizeAgentUpdateAsks,
	notRestartedText,
	startAgainText,
} from "@/lib/agents/agentUpdateAsk";

describe("what Update agents asks an agent", () => {
	it("says it comes from Dure, names the releases, and stays one line, which a terminal submits as one message", () => {
		const ask = finishUpText({ fromVersion: "0.2.142", toVersion: "0.2.150" });
		const after = startAgainText("0.2.150");
		for (const text of [ask, after, notRestartedText()]) {
			expect(text).toMatch(
				/^This message comes from Dure, not from a person\./,
			);
			expect(text).not.toContain("\n");
		}
		for (const text of [ask, after]) expect(text).toContain("0.2.150");
		expect(ask).toContain("you still run on 0.2.142");
		expect(startAgainText()).toContain(
			"Dure restarted you, in this conversation.",
		);
	});

	it("counts as asked only in the same session and for the same release", () => {
		const ask = { sessionId: "s1", version: "0.2.150" };
		expect(askedFor(ask, { sessionId: "s1", toVersion: "0.2.150" })).toBe(true);
		expect(askedFor(ask, { sessionId: "s2", toVersion: "0.2.150" })).toBe(
			false,
		);
		expect(askedFor(ask, { sessionId: "s1", toVersion: "0.2.151" })).toBe(
			false,
		);
		expect(askedFor(undefined, { sessionId: "s1", toVersion: "" })).toBe(false);
	});

	it("keeps stored asks of the right shape only", () => {
		const ask = { sessionId: "s1", version: "0.2.150" };
		expect(
			normalizeAgentUpdateAsks({
				a: { ...ask, more: 1 },
				b: null,
				c: { sessionId: 1 },
			}),
		).toEqual({ a: ask });
		for (const nothing of [undefined, null, "a", [ask], {}, { a: "s1" }])
			expect(normalizeAgentUpdateAsks(nothing)).toBeUndefined();
	});
});
