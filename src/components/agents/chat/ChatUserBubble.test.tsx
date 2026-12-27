import { describe, expect, it } from "vitest";
import { presentBubble } from "@/components/agents/chat/ChatUserBubble";
import { formatDureSendHeader } from "@/lib/agents/dureSendHeader";
import { cutNoticeWith } from "@/test/cutNoticeFixture";

describe("presentBubble", () => {
	it("shows a message Dure gave its agent again as it showed it at first", () => {
		const typed = "Run the tests.";
		const first = presentBubble(typed, undefined, undefined);
		expect(first.sent).toBeNull();
		expect(first.message.text).toBe(typed);
		expect(presentBubble(cutNoticeWith(typed), undefined, undefined)).toEqual(first);
	});

	it("keeps the caption of one that came through dure send", () => {
		const sent = `${formatDureSendHeader({ agentName: "lead" })} Run the tests.`;
		const first = presentBubble(sent, undefined, undefined);
		expect(first.sent?.agentName).toBe("lead");
		expect(first.message.text).toBe("Run the tests.");
		expect(presentBubble(cutNoticeWith(sent), undefined, undefined)).toEqual(first);
	});
});
