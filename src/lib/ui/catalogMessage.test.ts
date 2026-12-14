import { describe, expect, it } from "vitest";
import { catalogMessage, SEMANTIC_ID } from "./catalogMessage";

const english = {
	"agents.send": "Send",
	"agents.pending": "Waiting for a translation",
	AI: "AI",
};
const korean = { "agents.send": "보내기", AI: "인공지능" };

describe("catalogMessage", () => {
	it("reads a semantic ID in the language's catalog", () => {
		expect(catalogMessage("agents.send", korean, english)).toBe("보내기");
	});

	it("reads an ID the language has no entry for yet in English", () => {
		expect(catalogMessage("agents.pending", korean, english)).toBe(
			"Waiting for a translation",
		);
		expect(catalogMessage("agents.send", undefined, english)).toBe("Send");
	});

	it("reads an ID no catalog has as the ID itself", () => {
		expect(catalogMessage("agents.missing", korean, english)).toBe(
			"agents.missing",
		);
	});

	it("never reads other keys in English: they are source text", () => {
		expect(catalogMessage("에이전트 시작", korean, { "에이전트 시작": "Start" })).toBe(
			"에이전트 시작",
		);
		expect(catalogMessage("AI", korean, english)).toBe("인공지능");
		expect(catalogMessage("AI", {}, english)).toBe("AI");
	});
});

describe("SEMANTIC_ID", () => {
	it.each([
		"terminal.retiredPane.close",
		"environments.status.cleanup_failed",
		"chat.approval.approve_always",
	])("matches %s", (key) => expect(SEMANTIC_ID.test(key)).toBe(true));

	it.each(["AI", "Codex · rate limit", "에이전트 시작", "agents", "Agents.send", "agents.Send"])(
		"does not match %s",
		(key) => expect(SEMANTIC_ID.test(key)).toBe(false),
	);
});
