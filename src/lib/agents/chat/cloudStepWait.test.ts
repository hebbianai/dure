import { expect, it } from "vitest";
import { environmentStep } from "./cloudStepWait";

const a = { id: "a", name: "A" };
const b = { id: "b", name: "B" };

it("takes only an environment published since the press as the step", () => {
	expect(environmentStep("b", ["a"], [a])).toBe("waiting");
	expect(environmentStep("b", ["a"], [a, b])).toBe("ready");
	expect(environmentStep("b", ["a", "b"], [a, b])).toBe("waiting");
	expect(environmentStep("c", ["a"], [a, b])).toEqual(b);
	// Without a named environment, any new one may be the one Codex takes.
	expect(environmentStep(undefined, ["a"], [a])).toBe("waiting");
	expect(environmentStep(undefined, [], [a])).toBe("ready");
});
