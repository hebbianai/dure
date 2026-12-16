import { describe, expect, it } from "vitest";
import { pendingRequestShown } from "@/lib/agents/pendingAnswer";

describe("pendingRequestShown", () => {
	it("stays until this chat's answer reached the terminal", () => {
		const pending = { attentionId: "attention-3" };
		expect(pendingRequestShown(pending, undefined)).toBe(true);
		expect(
			pendingRequestShown(pending, {
				attentionId: "attention-3",
				state: "sending",
			}),
		).toBe(true);
		expect(
			pendingRequestShown(pending, { attentionId: "attention-3", state: "sent" }),
		).toBe(false);
		// A later request is shown even right after an answer to an earlier one.
		expect(
			pendingRequestShown(pending, { attentionId: "attention-2", state: "sent" }),
		).toBe(true);
		expect(pendingRequestShown(undefined, undefined)).toBe(false);
	});
});
