import { describe, expect, it } from "vitest";
import type {
	AgentChildResultsNoticeV1,
	ChildOutcomeV1,
} from "./agentConversationTypes";
import {
	agentNoticeGroups,
	agentNoticeOutcomeKey,
	agentNoticeTone,
} from "./agentNotice";

function notice(
	...parts: [name: string, outcome: ChildOutcomeV1][]
): AgentChildResultsNoticeV1 {
	return {
		kind: "child_results",
		parts: parts.map(([name, outcome]) => ({
			agentId: `agent-${name}`,
			name,
			outcome,
		})),
		revision: "3f2a",
	};
}

describe("agent notices", () => {
	it("draws attention only when a child asks the lead to act", () => {
		expect(agentNoticeTone(notice(["work-5", "turn_completed"]))).toBe("quiet");
		for (const outcome of [
			"input_required",
			"approval_required",
			"error",
			"dialog_open",
			"held_prompts",
			"exited",
			"session_ended",
			"stopped",
		] as const) {
			expect(
				agentNoticeTone(
					notice(["work-5", "turn_completed"], ["work-7", outcome]),
				),
			).toBe("attention");
		}
	});

	it("groups children by what became of them, named from the app's records first", () => {
		const groups = agentNoticeGroups(
			notice(
				["work-5", "turn_completed"],
				["work-7", "input_required"],
				["work-6", "turn_completed"],
			),
			(part) => (part.agentId === "agent-work-6" ? "Billing fix" : undefined),
		);
		expect(groups).toEqual([
			{ outcome: "turn_completed", names: ["work-5", "Billing fix"] },
			{ outcome: "input_required", names: ["work-7"] },
		]);
		expect(agentNoticeOutcomeKey("held_prompts", 1)).toBe(
			"agents.chat.notice.held_prompts.one",
		);
		expect(agentNoticeOutcomeKey("held_prompts", 2)).toBe(
			"agents.chat.notice.held_prompts.other",
		);
	});
});
