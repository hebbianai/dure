// @vitest-environment jsdom

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ChatSkippedHooks } from "@/components/agents/chat/ChatSkippedHooks";
import type { SkippedHook } from "@/lib/agents/chat/skippedHooks";
import { t } from "@/lib/i18n";

const STOP: SkippedHook = { event: "Stop", source: "project", reason: "new" };
const START: SkippedHook = {
	event: "SessionStart",
	source: "user",
	reason: "changed",
};

const row = () => document.querySelector("[data-skipped-hooks]");

function show(count: number, hooks: SkippedHook[]) {
	render(<ChatSkippedHooks skipped={{ count, hooks }} rowKey="row-1" />);
}

/** jsdom opens a disclosure without telling it. */
function open() {
	const details = row()?.querySelector("details");
	if (!details) throw new Error("expected a disclosure");
	details.open = true;
	fireEvent(details, new Event("toggle"));
}

const hookText = ({ event, source, reason }: SkippedHook) =>
	t("agents.chat.skippedHooks.hook", {
		event,
		source: t(`agents.chat.skippedHooks.source.${source}`),
		reason: t(`agents.chat.skippedHooks.reason.${reason}`),
	});

describe("the row about skipped hooks", () => {
	afterEach(cleanup);

	it("is one whole sentence, which opens onto the hooks", () => {
		show(2, [STOP, START]);
		expect(row()?.textContent).toBe(
			t("agents.chat.skippedHooks.other", { count: 2 }),
		);
		// A sentence about what to do is never cut off.
		expect(row()?.querySelector(".truncate")).toBeNull();
		open();
		expect(
			[...(row()?.querySelectorAll("li") ?? [])].map((li) => li.textContent),
		).toEqual([hookText(STOP), hookText(START)]);
	});

	it("speaks of one hook, and counts the ones the record doesn't name", () => {
		show(1, [STOP]);
		expect(row()?.textContent).toBe(t("agents.chat.skippedHooks.one"));
		cleanup();
		show(70, [STOP]);
		open();
		expect(row()?.querySelector("li:last-child")?.textContent).toBe(
			t("agents.chat.skippedHooks.more", { count: 69 }),
		);
		cleanup();
		show(1, []);
		expect(row()?.querySelector("details")).toBeNull();
	});
});
