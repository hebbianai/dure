import { describe, expect, it } from "vitest";
import {
	hostProgramAtRest,
	hostPromptTakesMessage,
} from "@/lib/agents/hostPromptAdmission";

describe("hostPromptTakesMessage", () => {
	it("takes a message at no attention and after a failed turn, as the Host admits it", () => {
		expect(hostPromptTakesMessage("none", undefined)).toBe(true);
		// An API or network error, an overload or a limit ended the turn at the
		// provider's own prompt.
		expect(hostPromptTakesMessage("error", undefined)).toBe(true);
		expect(hostPromptTakesMessage("error", "error")).toBe(true);
		expect(hostPromptTakesMessage("error", "idle")).toBe(true);
	});

	it("refuses over an approval, a question, a gate or a raised dialog", () => {
		expect(hostPromptTakesMessage("approval_required", undefined)).toBe(false);
		expect(hostPromptTakesMessage("input_required", undefined)).toBe(false);
	});

	it("refuses while the program reports its own dialog open, whatever the attention", () => {
		for (const attention of ["none", "error"] as const) {
			expect(hostPromptTakesMessage(attention, "blocked")).toBe(false);
		}
	});
});

describe("hostProgramAtRest", () => {
	it("treats idle, done and error as at rest and working, blocked and silence as not", () => {
		for (const state of ["idle", "done", "error"]) {
			expect(hostProgramAtRest(state)).toBe(true);
		}
		for (const state of ["working", "blocked", undefined]) {
			expect(hostProgramAtRest(state)).toBe(false);
		}
	});
});
