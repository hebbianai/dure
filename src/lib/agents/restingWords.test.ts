import { beforeEach, describe, expect, it } from "vitest";
import { restingText } from "@/lib/agents/restingWords";
import { setLang } from "@/lib/i18n";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

describe("restingText", () => {
	beforeEach(() => setLang("en"));

	it("says for how long in the largest unit, and nothing of it in the first minute", () => {
		const said = (ms: number) => restingText(1_000, 1_000 + ms);
		expect(said(MINUTE - 1)).toBe("Resting");
		expect(said(5 * MINUTE)).toBe("Resting · 5 min");
		expect(said(23 * HOUR)).toBe("Resting · 23 hr");
		expect(said(51 * HOUR)).toBe("Resting · 2 days");
	});
});
