import { describe, expect, it } from "vitest";
import type { DiffFileStat } from "@/lib/ipc";
import { parseRawNumstat } from "./rawNumstat";

/** The tokens of a `-z` answer, as the remote script frames them. */
function tokens(recorded: string): string[] {
	const parts = recorded.split("\0");
	expect(parts.pop()).toBe("");
	return parts;
}

function change(
	path: string,
	status: string,
	added: number | null,
	deleted: number | null,
	oldPath: string | null = null,
): DiffFileStat {
	return { path, oldPath, added, deleted, status };
}

// The same rows as `parse_raw_numstat`'s tests
// (`crates/dure-app/source-control/src/numstat.rs`), so the local and the
// remote review read one answer the same way.
describe("parseRawNumstat", () => {
	it("carries status letters and line counts", () => {
		expect(
			parseRawNumstat(
				tokens(
					":100644 100644 aaa bbb M\0src/app.ts\0:100644 100644 ccc ddd A\0src/new.ts\0" +
						"14\t3\tsrc/app.ts\0" +
						"9\t0\tsrc/new.ts\0",
				),
			),
		).toEqual([
			change("src/app.ts", "M", 14, 3),
			change("src/new.ts", "A", 9, 0),
		]);
	});

	it("keeps the path a rename came from, and the next file stays itself", () => {
		expect(
			parseRawNumstat(
				tokens(
					":100644 100644 aaa bbb R100\0src/old.ts\0src/new.ts\0" +
						":100644 100644 ccc ddd M\0other.ts\0" +
						"2\t0\t\0src/old.ts\0src/new.ts\0" +
						"1\t1\tother.ts\0",
				),
			),
		).toEqual([
			change("src/new.ts", "R", 2, 0, "src/old.ts"),
			change("other.ts", "M", 1, 1),
		]);
	});

	it("keeps a copy's own letter", () => {
		expect(
			parseRawNumstat(
				tokens(
					":100644 100644 aaa bbb C075\0src/a.ts\0src/b.ts\0" +
						"4\t1\t\0src/a.ts\0src/b.ts\0",
				),
			),
		).toEqual([change("src/b.ts", "C", 4, 1, "src/a.ts")]);
	});

	it("gives a binary file no counts rather than zero", () => {
		expect(
			parseRawNumstat(
				tokens(":100644 100644 aaa bbb M\0logo.png\0-\t-\tlogo.png\0"),
			),
		).toEqual([change("logo.png", "M", null, null)]);
	});

	it("reads a row without a raw record in the shape numstat gave it", () => {
		expect(
			parseRawNumstat(tokens("1\t0\tplain.ts\0" + "2\t2\t\0from.ts\0to.ts\0")),
		).toEqual([
			change("plain.ts", "M", 1, 0),
			change("to.ts", "R", 2, 2, "from.ts"),
		]);
	});

	it("keeps a tab and an arrow inside a name as part of the name", () => {
		expect(
			parseRawNumstat(
				tokens("1\t0\tnotes\twith tab\0" + "0\t2\tnotes => todo.md\0"),
			),
		).toEqual([
			change("notes\twith tab", "M", 1, 0),
			change("notes => todo.md", "M", 0, 2),
		]);
	});

	it("refuses a record cut short instead of shifting the files after it", () => {
		expect(() => parseRawNumstat(["2\t0\t", "from.ts"])).toThrow(/Truncated/);
		expect(() =>
			parseRawNumstat([":100644 100644 aaa bbb R100", "old.ts"]),
		).toThrow(/Truncated/);
		expect(() => parseRawNumstat(["2 0 plain.ts"])).toThrow(/Invalid numstat/);
	});
});
