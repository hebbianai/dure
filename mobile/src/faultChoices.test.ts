import { describe, expect, it, vi } from "vitest";
import { createFaultChoices, type FaultChoiceAnswer } from "./faultChoices";

const over = (settle: () => Promise<FaultChoiceAnswer>) => {
	const port = { changed: vi.fn(), readAgain: vi.fn(), settle: vi.fn(settle) };
	return { ...port, choices: createFaultChoices(port) };
};

describe("the choice for an agent that goes on after a fault (#4529)", () => {
	it("names the wait and the choice, and nothing else, once at a time", async () => {
		const { choices, settle } = over(async () => ({ outcome: "settled" }));
		const first = choices.choose("hub", "attempt-1", true);
		expect(choices.of("attempt-1")).toBe("sending");
		await Promise.all([first, choices.choose("hub", "attempt-1", false)]);
		expect(settle.mock.calls).toEqual([["hub", "attempt-1", true]]);
		expect(choices.of("attempt-1")).toBe("goes_on");
		expect(choices.of("attempt-2")).toBeUndefined();
	});

	it.each([
		["settled", false],
		["over", true],
		["over", false],
	] as const)("leaves the rest to the computer's list after %s (go on: %s)", async (outcome, goOn) => {
		const { choices, readAgain } = over(async () => ({ outcome }));
		await choices.choose("hub", "attempt-1", goOn);
		expect(choices.of("attempt-1")).toBe("over");
		expect(readAgain).toHaveBeenCalledTimes(1);
	});

	it("takes another press after one that did not go through", async () => {
		const { choices, settle, readAgain } = over(async () => ({ outcome: "unavailable" }));
		await choices.choose("hub", "attempt-1", true);
		expect(choices.of("attempt-1")).toBe("unavailable");
		expect(readAgain).toHaveBeenCalledTimes(1);
		settle.mockRejectedValueOnce(new Error("unreachable"));
		await choices.choose("hub", "attempt-1", true);
		expect(choices.of("attempt-1")).toBe("not_reached");
		expect(readAgain).toHaveBeenCalledTimes(2);
		settle.mockResolvedValueOnce({ outcome: "settled" });
		await choices.choose("hub", "attempt-1", true);
		expect(choices.of("attempt-1")).toBe("goes_on");
	});
});
