// @vitest-environment jsdom

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ChatConversationSummary } from "@/components/agents/chat/ChatConversationSummary";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";

const recordedAtMs = Date.parse("2026-12-13T05:41:07.000Z");

const row = () => document.querySelector("[data-conversation-summary]");
const label = () => t("agents.chat.conversationSummarized");

describe("a compacted conversation's summary", () => {
	afterEach(cleanup);

	it("is one folded line with its time, which opens onto the Markdown", () => {
		render(
			<ChatConversationSummary
				markdown={"Summary:\n\n- **Fix** the menu"}
				recordedAtMs={recordedAtMs}
				rowKey="row-1"
			/>,
		);
		expect(row()?.textContent).toBe(
			`${label()}·${momentLabel(recordedAtMs, Date.now())}`,
		);
		const details = row()?.querySelector("details");
		if (!details) throw new Error("expected a disclosure");
		// jsdom opens a disclosure without telling it.
		details.open = true;
		fireEvent(details, new Event("toggle"));
		expect(row()?.querySelector("li strong")?.textContent).toBe("Fix");
	});

	it("is only the line when the provider kept the summary and the time", () => {
		render(
			<ChatConversationSummary markdown="" recordedAtMs={0} rowKey="row-1" />,
		);
		expect(row()?.textContent).toBe(label());
		expect(row()?.querySelector("details")).toBeNull();
	});
});
