import { describe, expect, it } from "vitest";
import { answerBy } from "./roundTripDispatch";

const asked = (answer_within_ms: number) => ({
	request_id: "start-agent-1",
	answer_within_ms,
});

describe("answerBy", () => {
	it("stops watching before the hub stops listening", () => {
		const by = answerBy(asked(16_000), 1_000);

		expect(by).toBeGreaterThan(1_000);
		expect(by).toBeLessThan(1_000 + 16_000);
	});

	it("answers at once when the hub listens for less than the answer needs", () => {
		expect(answerBy(asked(500), 1_000)).toBe(1_000);
	});

	it("answers at once when the question carries no usable deadline", () => {
		expect(answerBy(asked(Number.NaN), 1_000)).toBe(1_000);
		expect(
			answerBy({ request_id: "old" } as Parameters<typeof answerBy>[0], 1_000),
		).toBe(1_000);
	});
});
