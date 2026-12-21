import { describe, expect, it } from "vitest";
import {
	rememberShownRequest,
	type ShownRequestMemory,
} from "@/lib/agents/endedRequest";

const asked = { requestId: "attention-1", generation: "epoch-1" };

describe("a request whose card was shown", () => {
	it("is remembered while it is shown, and the next one replaces it", () => {
		const memory = rememberShownRequest(undefined, {
			shown: asked,
			pending: ["attention-1"],
			generation: "epoch-1",
			exited: false,
		});
		expect(memory).toEqual(asked);
		const next = { requestId: "attention-2", generation: "epoch-1" };
		expect(
			rememberShownRequest(memory, {
				shown: next,
				pending: ["attention-2"],
				generation: "epoch-1",
				exited: false,
			}),
		).toEqual(next);
	});

	it("is forgotten without a word once it leaves while its session runs on: someone answered it", () => {
		expect(
			rememberShownRequest(asked, {
				pending: [],
				generation: "epoch-1",
				exited: false,
			}),
		).toBeUndefined();
	});

	it("stays while the agent has yet to take this surface's answer", () => {
		expect(
			rememberShownRequest(asked, {
				pending: ["attention-1"],
				generation: "epoch-1",
				exited: false,
			}),
		).toBe(asked);
	});

	it("ended without an answer when its session ended or a restart replaced it", () => {
		for (const observed of [
			{ generation: "epoch-1", exited: true },
			{ generation: "epoch-2", exited: false },
		]) {
			const ended = rememberShownRequest(asked, { pending: [], ...observed });
			expect(ended).toEqual({ ...asked, ended: true });
			// It stays said until another request is shown.
			expect(
				rememberShownRequest(ended, {
					pending: [],
					generation: "epoch-2",
					exited: false,
				}),
			).toBe(ended);
			expect(
				rememberShownRequest(ended, {
					shown: { requestId: "attention-1", generation: "epoch-2" },
					pending: ["attention-1"],
					generation: "epoch-2",
					exited: false,
				}),
			).toEqual({ requestId: "attention-1", generation: "epoch-2" });
		}
	});

	it("is not called ended while the runtime can't be seen", () => {
		expect(
			rememberShownRequest(asked, { pending: [], exited: false }),
		).toBe(asked);
	});

	it("is remembered once answered and never said to end after a later restart", () => {
		let memory: ShownRequestMemory | undefined = asked;
		memory = rememberShownRequest(memory, {
			pending: [],
			generation: "epoch-1",
			exited: false,
		});
		memory = rememberShownRequest(memory, {
			pending: [],
			generation: "epoch-2",
			exited: false,
		});
		expect(memory).toBeUndefined();
	});
});
