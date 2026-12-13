// @vitest-environment jsdom

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ChatConversationSummary } from "@/components/agents/chat/ChatConversationSummary";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";

const recordedAtMs = Date.parse("2026-12-13T05:41:07.000Z");

const row = () => document.querySelector("[data-conversation-summary]");
const label = () => t("agents.chat.summary.label");
const time = () => momentLabel(recordedAtMs, Date.now());

type Summary = Parameters<typeof ChatConversationSummary>[0]["summary"];

function show(summary: Omit<Summary, "type">, at = recordedAtMs) {
	render(
		<ChatConversationSummary
			summary={{ type: "conversation_summary", ...summary }}
			recordedAtMs={at}
			rowKey="row-1"
		/>,
	);
}

/** jsdom opens a disclosure without telling it. */
function open() {
	const details = row()?.querySelector("details");
	if (!details) throw new Error("expected a disclosure");
	details.open = true;
	fireEvent(details, new Event("toggle"));
}

describe("a compacted conversation's summary", () => {
	afterEach(cleanup);

	it("is one folded line with its time, which opens onto the Markdown", () => {
		show({ markdown: "Summary:\n\n- **Fix** the menu" });
		expect(row()?.textContent).toBe(`${label()}·${time()}`);
		open();
		expect(row()?.querySelector("li strong")?.textContent).toBe("Fix");
	});

	it("says what set it off", () => {
		show({ markdown: "Summary", trigger: "auto" });
		expect(row()?.textContent).toBe(
			`${t("agents.chat.summary.automatic")}·${time()}`,
		);
		cleanup();
		show({ markdown: "Summary", trigger: "manual", command: "/compact" });
		expect(row()?.textContent).toBe(
			`${label()}·${t("agents.chat.summary.typed")}·${time()}`,
		);
		// The line names the command already.
		open();
		expect(row()?.textContent?.split("/compact")).toHaveLength(2);
	});

	it("names no command when none is known to have led to it", () => {
		show({ markdown: "Summary", trigger: "manual" });
		expect(row()?.textContent).toBe(`${label()}·${time()}`);
	});

	it("keeps what the person told the command behind the line", () => {
		const command = "/compact Keep the menu work";
		show({ markdown: "Summary", trigger: "manual", command });
		expect(row()?.textContent).not.toContain("Keep the menu work");
		open();
		expect(row()?.textContent).toContain(command);
	});

	it("is only the line when the provider kept the summary and the time", () => {
		show({ markdown: "" }, 0);
		expect(row()?.textContent).toBe(label());
		expect(row()?.querySelector("details")).toBeNull();
	});
});
