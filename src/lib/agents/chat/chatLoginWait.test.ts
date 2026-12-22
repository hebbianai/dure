import { describe, expect, it } from "vitest";
import { chatLoginWait } from "@/lib/agents/chat/chatLoginWait";
import { resumeLoginRefusal } from "@/lib/agents/ownLoginCause";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import {
	AGENT_LOGIN_FAILURES,
	RESUME_LOGIN_REFUSALS,
} from "../../../../cli/lib/contracts/agent-login-failures.mjs";

const activity = (
	patch: Partial<DureAgentActivityV1> = {},
): DureAgentActivityV1 => ({
	agentId: "agent-1",
	interactionSessionId: "interaction-1",
	lifecycle: "running",
	activity: "waiting",
	attention: "error",
	attentionId: "login:runtime-1:message-1",
	timelineEpoch: "timeline-1",
	turnCompletedSequence: "0",
	...patch,
});

describe("chatLoginWait", () => {
	it("maps every own-login code to the exact Resume copy and never shows raw codes", () => {
		const codes = [
			...AGENT_LOGIN_FAILURES,
			...Object.keys(RESUME_LOGIN_REFUSALS),
		];
		for (const code of codes) {
			const expected = resumeLoginRefusal(code);
			expect(expected, code).toBeDefined();
			const result = chatLoginWait(
				activity({ reasonCode: code }),
				"interaction-1",
			);
			expect(result, code).toEqual(expected);
			expect(result?.message, code).not.toContain(code);
		}
	});

	it("returns undefined for unknown codes and older backends without reasonCode", () => {
		for (const reasonCode of [
			undefined,
			"some_unknown_future_code",
			"provider_turn_failed",
		]) {
			expect(
				chatLoginWait(activity({ reasonCode }), "interaction-1"),
				String(reasonCode),
			).toBeUndefined();
		}
	});

	it("ignores non-matching sessions or non-error states", () => {
		const stale = "managed_provider_credential_stale";
		expect(
			chatLoginWait(activity({ reasonCode: stale }), "other-session"),
		).toBeUndefined();
		expect(
			chatLoginWait(
				activity({ reasonCode: stale, lifecycle: "exited" }),
				"interaction-1",
			),
		).toBeUndefined();
		expect(
			chatLoginWait(
				activity({ reasonCode: stale, activity: "working" }),
				"interaction-1",
			),
		).toBeUndefined();
		expect(
			chatLoginWait(
				activity({ reasonCode: stale, attention: "none" }),
				"interaction-1",
			),
		).toBeUndefined();
		expect(chatLoginWait(undefined, "interaction-1")).toBeUndefined();
	});
});
