import { describe, expect, it } from "vitest";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { workRowsAsShown } from "@/lib/work/workListedRows";
import { noChoices, type WorkListChoices } from "@/lib/work/workSections";

describe("workRowsAsShown", () => {
	const listed = (key: string, more: Partial<WorkConversationRow> = {}): WorkConversationRow => ({
		key,
		waits: false,
		...more,
	});
	const order = (rows: WorkConversationRow[], choices: WorkListChoices = noChoices, startedKey?: string) =>
		workRowsAsShown({ rows, every: rows }, choices, () => undefined, startedKey).map(
			({ row, waits }) => `${row.key}${waits ? " waits" : ""}`,
		);

	it("lists what waits first, as Work shows it at its top", () => {
		// Work's list puts a pinned row before one that waits; Work's screen
		// shows what waits at its top.
		const rows = [listed("pinned"), listed("asks", { waits: true }), listed("rests")];
		expect(order(rows)).toEqual(["asks waits", "pinned", "rests"]);
	});

	it("leaves out the rows the person hid, and marks those they marked unread", () => {
		const rows = [listed("kept"), listed("hidden"), listed("marked")];
		const choices = { ...noChoices, hidden: { hidden: "no-message" }, unread: { marked: "no-message" } };
		expect(order(rows, choices)).toEqual(["marked waits", "kept"]);
	});

	it("lists the conversation New has just started before all", () => {
		const rows = [listed("asks", { waits: true }), listed("new")];
		expect(order(rows, noChoices, "new")).toEqual(["new", "asks waits"]);
	});
});
