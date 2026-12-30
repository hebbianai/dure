import { describe, expect, it } from "vitest";
import { hostWaitOf, onlyPersonResolves, parseInputReason, waitsInTerminal } from "./inputReason";

const HELD = { count: 3, sinceUnixMs: 1 };

describe("parseInputReason", () => {
	it("reads the reasons it knows beside an input wait", () => {
		expect(
			parseInputReason(
				{ attention: "input_required", inputReason: "terminal_dialog" },
				undefined,
			),
		).toBe("terminal_dialog");
		expect(
			parseInputReason(
				{ attention: "input_required", inputReason: "held_prompts" },
				HELD,
			),
		).toBe("held_prompts");
		expect(
			parseInputReason(
				{ attention: "input_required", inputReason: "first_run_prompt" },
				undefined,
			),
		).toBe("first_run_prompt");
		expect(
			parseInputReason(
				{ attention: "input_required", inputReason: "start_held" },
				undefined,
			),
		).toBe("start_held");
	});

	it("reads anything else as a plain input wait", () => {
		for (const [runtime, held] of [
			[{ attention: "input_required", inputReason: "signed_out" }, undefined],
			[{ attention: "input_required", inputReason: 7 }, undefined],
			[
				{ attention: "approval_required", inputReason: "terminal_dialog" },
				undefined,
			],
			[{ attention: "none", inputReason: "held_prompts" }, HELD],
			// Held prompts wait on the person only while some are held.
			[{ attention: "input_required", inputReason: "held_prompts" }, undefined],
		] as const) {
			expect(parseInputReason(runtime, held)).toBeUndefined();
		}
	});
});

describe("hostWaitOf", () => {
	it("names the wait a running agent's Host raised, with what it holds", () => {
		expect(
			hostWaitOf({ lifecycle: "running", inputReason: "terminal_dialog" }),
		).toEqual({ reason: "terminal_dialog" });
		expect(
			hostWaitOf({ lifecycle: "running", inputReason: "first_run_prompt" }),
		).toEqual({ reason: "first_run_prompt" });
		expect(
			hostWaitOf({ lifecycle: "running", inputReason: "start_held" }),
		).toEqual({ reason: "start_held" });
		expect(
			hostWaitOf({
				lifecycle: "running",
				inputReason: "held_prompts",
				heldPrompts: HELD,
			}),
		).toEqual({ reason: "held_prompts", count: 3 });
	});

	it("names nothing for a plain wait, an exited agent or no state", () => {
		expect(hostWaitOf(undefined)).toBeUndefined();
		expect(hostWaitOf({ lifecycle: "running" })).toBeUndefined();
		expect(
			hostWaitOf({ lifecycle: "running", inputReason: "held_prompts" }),
		).toBeUndefined();
		expect(
			hostWaitOf({
				lifecycle: "exited",
				inputReason: "held_prompts",
				heldPrompts: HELD,
			}),
		).toBeUndefined();
	});
});

describe("waitsInTerminal", () => {
	it("holds for what the terminal shows, not for messages unsent text holds", () => {
		for (const reason of [
			"terminal_dialog",
			"first_run_prompt",
			"start_held",
		] as const) {
			expect(waitsInTerminal({ reason })).toBe(true);
		}
		expect(waitsInTerminal({ reason: "held_prompts", count: 1 })).toBe(false);
		expect(waitsInTerminal(undefined)).toBe(false);
	});
});

it("carries the exact resume choice only for the person", () => {
	const runtime = { lifecycle: "running", attention: "input_required", inputReason: "resume_choice", attentionId: "a1" };
	const inputReason = parseInputReason(runtime, undefined);
	expect(onlyPersonResolves(inputReason)).toBe(true);
	expect(hostWaitOf({ ...runtime, inputReason })).toEqual({ reason: "resume_choice", attentionId: "a1" });
});
