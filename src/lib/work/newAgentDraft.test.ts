import { describe, expect, it } from "vitest";
import {
	accountAtLimit,
	appendNewAgentDraft,
	onlyCurrentLead,
} from "./newAgentDraft";

describe("New agent draft", () => {
	it("blocks only known exhausted windows that have not reset", () => {
		expect(accountAtLimit([undefined, null], 100)).toBe(false);
		expect(accountAtLimit([{ usedPercent: 100, resetsAtMs: 101 }], 100)).toBe(
			true,
		);
		expect(accountAtLimit([{ usedPercent: 100, resetsAtMs: 99 }], 100)).toBe(
			false,
		);
		expect(accountAtLimit([{ usedPercent: 100, resetsAtMs: null }], 100)).toBe(
			true,
		);
	});
	it("appends the moved note and files without changing the destination's send state", () => {
		const draft = {
			body: "Already here",
			files: [],
			chosen: [],
			sending: false,
		};
		expect(appendNewAgentDraft(draft, { ...draft, body: "New note" })).toEqual({
			body: "Already here\n\nNew note",
			files: [],
		});
	});
	it("offers only one known current lead of the exact project", () => {
		const lead = { projectId: "cedar", lead: true, current: true };
		expect(onlyCurrentLead("cedar", [lead])).toBe(lead);
		expect(onlyCurrentLead("cedar", [lead, { ...lead }])).toBeUndefined();
		expect(onlyCurrentLead(null, [lead])).toBeUndefined();
		expect(
			onlyCurrentLead("cedar", [{ ...lead, current: false }]),
		).toBeUndefined();
	});
});
