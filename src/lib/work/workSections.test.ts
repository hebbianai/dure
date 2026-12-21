import { describe, expect, it } from "vitest";
import { RESTING_SHOWN, type WorkConversationRow } from "@/lib/work/conversationList";
import { changeRow, noChoices, organizeWorkRows, rowChoices } from "@/lib/work/workSections";

function row(key: string): WorkConversationRow {
	return { key, waits: false };
}

describe("Work sections", () => {
	it("brings a search result into its new section and applies the cap only to ungrouped rows", () => {
		const rows = Array.from({ length: RESTING_SHOWN + 2 }, (_, i) => row(String(i)));
		const result = row("server\nmanaged");
		const list = { rows, every: [...rows, result] };
		const first = changeRow(noChoices, result, { operation: "move", section: "  Cafe\u0301 " });
		const next = changeRow(first, rows[1], { operation: "move", section: "Café" });
		const view = organizeWorkRows(list, next);
		expect(view.names).toEqual(["Café"]);
		expect(view.rows.slice(0, 3)).toEqual([rows[1], result, rows[0]]);
		expect([...view.headings]).toEqual([[rows[1].key, "Café"], [rows[0].key, null]]);
		expect(view.shown).toBe(RESTING_SHOWN + 2);
		expect(organizeWorkRows(list, changeRow(first, result, { operation: "ungroup" }))).toMatchObject({
			rows,
			names: [],
			shown: RESTING_SHOWN,
		});
	});

	it("keeps a waiting row at the top only once and remembers where it returns", () => {
		const a = row("a");
		const b = row("b");
		const c = { ...row("c"), waits: true };
		const choices = changeRow(noChoices, c, { operation: "move", section: "Build" });
		const rows = [c, a, b];
		const view = organizeWorkRows({ rows, every: rows }, choices);
		expect(view.names).toEqual(["Build"]);
		expect(view.rows).toEqual(rows);
		expect(view.headings.size).toBe(0);
		const quiet = [a, b, { ...c, waits: false }];
		expect(organizeWorkRows({ rows: quiet, every: quiet }, choices).headings.get(c.key)).toBe("Build");
	});

	it("keeps the last hidden row reachable and surfaces a request without hiding the agent", () => {
		const a = row("local\na");
		const choices = changeRow(noChoices, a, { operation: "hide" });
		expect(organizeWorkRows({ rows: [a], every: [a] }, choices)).toMatchObject({ rows: [], hidden: [a] });
		const request = {
			...a, waits: true,
			agent: { profile: "local", id: "a", managed: false, leads: false, session: "live", needsPerson: true },
		} as const;
		expect(rowChoices(request, choices)).toMatchObject({ hidden: false, canHide: false });
		expect(organizeWorkRows({ rows: [request], every: [request] }, choices).rows).toEqual([request]);
	});
});
