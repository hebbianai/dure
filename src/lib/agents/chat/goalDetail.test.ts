import { describe, expect, it } from "vitest";
import { goalDetailLine } from "./goalDetail";

describe("goalDetailLine", () => {
	it("words the stops a person acts on", () => {
		expect(goalDetailLine("permission_declined")).toEqual({
			key: "agents.goal.detail.permissionDeclined",
		});
		expect(goalDetailLine("question_declined")).toEqual({
			key: "agents.goal.detail.questionDeclined",
		});
	});

	it.each([
		"turn_failed",
		"conversation_changed",
		"tool_canceled: commandExecution",
		"agent_goal_store_failed",
	])("shows no line for the code %j", (code) => {
		expect(goalDetailLine(code)).toBeUndefined();
	});

	it("keeps a detail a person or an agent wrote", () => {
		for (const text of [
			"Both segments are complete",
			"Waiting for the release window",
			"constructor",
			"출시 창을 기다리는 중",
		])
			expect(goalDetailLine(text)).toEqual({ text });
	});

	it("shows nothing without a detail", () => {
		expect(goalDetailLine(null)).toBeUndefined();
		expect(goalDetailLine("")).toBeUndefined();
	});
});
