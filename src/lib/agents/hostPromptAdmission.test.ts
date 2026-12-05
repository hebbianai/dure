import { describe, expect, it } from "vitest";
import {
	hostPromptTakesMessage,
	hostTurnRuns,
} from "@/lib/agents/hostPromptAdmission";

describe("hostTurnRuns", () => {
	it("is the provider's own turn: working, and not only on background work", () => {
		expect(hostTurnRuns({ activity: "working" })).toBe(true);
		expect(hostTurnRuns({ activity: "waiting" })).toBe(false);
	});

	/** A lead whose turn ended with child agents, shells, monitors or a
	 * scheduled wakeup still running reads working for hours; the Host
	 * admits a prompt there as at an idle prompt (#1203). */
	it("is over when only background work runs after the turn ended", () => {
		expect(hostTurnRuns({ activity: "working", backgroundWork: true })).toBe(
			false,
		);
		expect(hostTurnRuns({ activity: "waiting", backgroundWork: true })).toBe(
			false,
		);
	});
});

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
