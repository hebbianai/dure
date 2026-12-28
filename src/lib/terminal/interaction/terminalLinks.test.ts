import { create } from "@bufbuild/protobuf";
import { describe, expect, it } from "vitest";
import {
	CellStyleSchema,
	GraphemeSchema,
	HyperlinkSchema,
	RowTermination,
	TerminalCellSchema,
	TerminalRowSchema,
	TerminalTablesSchema,
} from "@/contracts/terminalStateProtocol";
import type { FileLocationContext } from "@/lib/files/fileLocation";
import {
	isPlainTerminalLinkGesture,
	isTerminalLinkGesture,
	isTerminalLinkModifier,
	terminalLinkDestination,
	terminalTextLinkAt,
	terminalViewportLinkAt,
	textPathLinks,
} from "./terminalLinks";

/** The link under the first occurrence of `needle` in `text`. */
function linkAt(text: string, needle: string, offset = 0) {
	const index = text.indexOf(needle);
	if (index < 0) throw new Error(`${needle} not in ${text}`);
	return terminalTextLinkAt(text, index + offset);
}

describe("terminal text links", () => {
	it("finds an http(s) URL under the pointer and drops sentence punctuation", () => {
		const text = "Local: http://localhost:5173/app. Ready";
		expect(linkAt(text, "localhost")).toEqual({
			kind: "url",
			url: "http://localhost:5173/app",
			start: 7,
			end: 32,
		});
		expect(linkAt(text, "Ready")).toBeNull();
	});

	it("keeps balanced brackets in a URL and drops the ones that close prose", () => {
		expect(
			linkAt("see https://en.wikipedia.org/wiki/Tree_(graph)", "wiki"),
		).toMatchObject({ url: "https://en.wikipedia.org/wiki/Tree_(graph)" });
		expect(
			linkAt("[docs](https://example.com/guide)", "example"),
		).toMatchObject({ url: "https://example.com/guide" });
	});

	it("reads path:line:col, path:line and the TypeScript path(line,col) form", () => {
		expect(linkAt("  --> src/main.rs:12:5", "main")).toEqual({
			kind: "path",
			path: "src/main.rs",
			line: 12,
			column: 5,
			start: 6,
			end: 22,
		});
		expect(linkAt("./main.go:7: undefined: x", "main")).toMatchObject({
			path: "./main.go",
			line: 7,
		});
		expect(linkAt("src/app.ts(41,9): error TS2322", "app")).toMatchObject({
			path: "src/app.ts",
			line: 41,
			column: 9,
		});
	});

	it("ends the link at grep's line number, before the matched text", () => {
		const text = "src/lib/a.ts:30:const value = 1";
		expect(linkAt(text, "a.ts")).toMatchObject({
			path: "src/lib/a.ts",
			line: 30,
			end: 15,
		});
		expect(linkAt(text, "const")).toBeNull();
	});

	it("strips the brackets and quotes around a path", () => {
		expect(linkAt("(see src/a.ts:3).", "src")).toMatchObject({
			path: "src/a.ts",
			line: 3,
		});
		expect(linkAt('File "/srv/app/main.py", line 4', "main")).toMatchObject({
			path: "/srv/app/main.py",
		});
		expect(linkAt("app/(marketing)/page.tsx:2", "page")).toMatchObject({
			path: "app/(marketing)/page.tsx",
			line: 2,
		});
	});

	it("accepts file names, rooted paths and Windows paths", () => {
		expect(linkAt("edit README.md first", "README")).toMatchObject({
			path: "README.md",
		});
		expect(linkAt("cat /etc/hosts", "hosts")).toMatchObject({
			path: "/etc/hosts",
		});
		expect(linkAt("saved ~/Desktop/shot.png", "shot")).toMatchObject({
			path: "~/Desktop/shot.png",
		});
		expect(linkAt("C:\\work\\app\\main.ts:3:1 error", "main")).toMatchObject({
			path: "C:\\work\\app\\main.ts",
			line: 3,
			column: 1,
		});
	});

	it("does not treat words, numbers, hosts or addresses as paths", () => {
		for (const [text, needle] of [
			["read and/or write", "and"],
			["took 1/2 of the time", "1/2"],
			["listening on localhost:3000", "localhost"],
			["bound to 127.0.0.1:8080", "127"],
			["version v1.2.3", "v1"],
			["mail me@example.com", "me@"],
			["config --out=", "out"],
			["dir src/components/", "components"],
		] as const) {
			expect(linkAt(text, needle), text).toBeNull();
		}
	});

	it("ignores line zero and keeps a path without a column", () => {
		expect(linkAt("src/a.ts:0", "src")).toBeNull();
		expect(linkAt("src/a.ts:4:0", "src")).toEqual({
			kind: "path",
			path: "src/a.ts",
			line: 4,
			start: 0,
			end: 12,
		});
	});
});

const graphemes = [..."ab src/x.ts:3 cd界"].map((text) =>
	create(GraphemeSchema, { text, displayWidth: text === "界" ? 2 : 1 }),
);
const tables = create(TerminalTablesSchema, {
	graphemes,
	styles: [
		create(CellStyleSchema),
		create(CellStyleSchema, { hyperlinkIndex: 1 }),
	],
	hyperlinks: [create(HyperlinkSchema, { uri: "https://example.com/" })],
});
const cells = (from: number, to: number, styleIndex = 0) =>
	Array.from({ length: to - from }, (_, offset) =>
		create(TerminalCellSchema, { graphemeIndex: from + offset, styleIndex }),
	);

describe("every path a text names", () => {
	it("finds each path in order, with its line, as a click on it would", () => {
		const text =
			"The review is in /home/me/briefs/review.md; see (src/app.ts:12:3), lib\\a.ts(4,2) and ~/notes.md.";
		expect(
			textPathLinks(text).map(({ path, line, column, start, end }) => ({
				path,
				line,
				column,
				text: text.slice(start, end),
			})),
		).toEqual([
			{
				path: "/home/me/briefs/review.md",
				line: undefined,
				column: undefined,
				text: "/home/me/briefs/review.md",
			},
			{ path: "src/app.ts", line: 12, column: 3, text: "src/app.ts:12:3" },
			{ path: "lib\\a.ts", line: 4, column: 2, text: "lib\\a.ts(4,2)" },
			{
				path: "~/notes.md",
				line: undefined,
				column: undefined,
				text: "~/notes.md",
			},
		]);
	});

	it("ends a path before a particle that follows it, as Korean writes one", () => {
		expect(
			textPathLinks(
				"리뷰는 /home/me/briefs/review.md에 있고, 수정은 src/app.ts:12에서 했습니다. 문서/메모는 그대로입니다.",
			).map(({ path, line }) => ({ path, line })),
		).toEqual([
			{ path: "/home/me/briefs/review.md", line: undefined },
			{ path: "src/app.ts", line: 12 },
		]);
		// A name in another script keeps its letters.
		expect(textPathLinks("열기: ~/문서/보고서.md")[0]?.path).toBe(
			"~/문서/보고서.md",
		);
	});

	it("finds no path in a web address, an email or plain words", () => {
		expect(
			textPathLinks(
				"See https://example.com/docs/a.md or write me@example.com, and/or 24/7 for 1/2 of it.",
			),
		).toEqual([]);
	});
});

describe("terminal viewport links", () => {
	// "ab src/x.ts:3 cd界" soft-wrapped after "ab src/x", then a second line.
	const rows = [
		create(TerminalRowSchema, {
			rowId: 1n,
			logicalLineId: 5n,
			logicalCellOffset: 0,
			logicalCellSpan: 8,
			cells: cells(0, 8),
			termination: RowTermination.SOFT_WRAP,
		}),
		create(TerminalRowSchema, {
			rowId: 2n,
			logicalLineId: 5n,
			logicalCellOffset: 8,
			logicalCellSpan: 10,
			continuesFromPrevious: true,
			cells: cells(8, 17),
			termination: RowTermination.HARD_BREAK,
		}),
		create(TerminalRowSchema, {
			rowId: 3n,
			logicalLineId: 6n,
			logicalCellOffset: 0,
			logicalCellSpan: 2,
			cells: cells(0, 2, 1),
			termination: RowTermination.HARD_BREAK,
		}),
	];

	it("joins a soft-wrapped path and finds it from either physical row", () => {
		const expected = {
			link: { kind: "path", path: "src/x.ts", line: 3 },
			// The cells it covers on each row it wraps over.
			spans: [
				{ row: 0, startColumn: 3, endColumn: 8 },
				{ row: 1, startColumn: 0, endColumn: 5 },
			],
		};
		expect(terminalViewportLinkAt(rows, tables, 0, 4)).toMatchObject(expected);
		expect(terminalViewportLinkAt(rows, tables, 1, 2)).toMatchObject(expected);
	});

	it("covers both columns of a wide grapheme in the link", () => {
		const wide = create(TerminalTablesSchema, {
			graphemes: [..."see 界.md"].map((text) =>
				create(GraphemeSchema, { text, displayWidth: text === "界" ? 2 : 1 }),
			),
			styles: [create(CellStyleSchema)],
		});
		const line = [
			create(TerminalRowSchema, {
				rowId: 1n,
				logicalLineId: 1n,
				logicalCellSpan: 9,
				cells: cells(0, 8),
				termination: RowTermination.HARD_BREAK,
			}),
		];
		expect(terminalViewportLinkAt(line, wide, 0, 5)).toEqual({
			link: { kind: "path", path: "界.md", start: 4, end: 8 },
			spans: [{ row: 0, startColumn: 4, endColumn: 9 }],
		});
	});

	// The Host sends no cell for the last column of a row when a wide character
	// didn't fit there.
	it("follows a path over a wide character that didn't fit in its row", () => {
		const wide = create(TerminalTablesSchema, {
			graphemes: [..."ab/界.md"].map((text) =>
				create(GraphemeSchema, { text, displayWidth: text === "界" ? 2 : 1 }),
			),
			styles: [create(CellStyleSchema)],
		});
		const wrapped = [
			create(TerminalRowSchema, {
				rowId: 1n,
				logicalLineId: 1n,
				logicalCellSpan: 3,
				cells: cells(0, 3),
				termination: RowTermination.SOFT_WRAP,
			}),
			create(TerminalRowSchema, {
				rowId: 2n,
				logicalLineId: 1n,
				logicalCellOffset: 3,
				logicalCellSpan: 5,
				continuesFromPrevious: true,
				cells: cells(3, 7),
				termination: RowTermination.HARD_BREAK,
			}),
		];
		expect(terminalViewportLinkAt(wrapped, wide, 1, 0)).toEqual({
			link: { kind: "path", path: "ab/界.md", start: 0, end: 7 },
			spans: [
				{ row: 0, startColumn: 0, endColumn: 3 },
				{ row: 1, startColumn: 0, endColumn: 5 },
			],
		});
	});

	it("maps columns past a wide grapheme and outside the text to nothing", () => {
		expect(terminalViewportLinkAt(rows, tables, 1, 7)).toBeNull();
		expect(terminalViewportLinkAt(rows, tables, 1, 9)).toBeNull();
		expect(terminalViewportLinkAt(rows, tables, 1, 40)).toBeNull();
		expect(terminalViewportLinkAt(rows, tables, 9, 0)).toBeNull();
	});

	it("leaves a cell with an OSC 8 hyperlink to its anchor", () => {
		expect(terminalViewportLinkAt(rows, tables, 2, 0)).toBeNull();
	});
});

describe("a Markdown link printed as it was written", () => {
	it("opens the path under the pointer, in its text and in its destination", () => {
		const text = "See [/srv/a.csv](/srv/out/b.csv:12).";
		expect(linkAt(text, "a.csv")).toEqual({
			kind: "path",
			path: "/srv/a.csv",
			start: 5,
			end: 15,
		});
		expect(linkAt(text, "b.csv")).toEqual({
			kind: "path",
			path: "/srv/out/b.csv",
			line: 12,
			start: 17,
			end: 34,
		});
		expect(linkAt(text, "](")).toBeNull();
		// Brackets inside a path stay part of it.
		expect(linkAt("app/(shop)/[id]/page.tsx", "page")).toMatchObject({
			path: "app/(shop)/[id]/page.tsx",
		});
	});
});

describe("terminal link gestures", () => {
	const pointer = {
		button: 0,
		metaKey: false,
		ctrlKey: false,
		altKey: false,
	};

	it("uses Cmd on macOS and Ctrl elsewhere", () => {
		expect(isTerminalLinkGesture({ ...pointer, metaKey: true }, "macos")).toBe(
			true,
		);
		expect(isTerminalLinkGesture({ ...pointer, ctrlKey: true }, "macos")).toBe(
			false,
		);
		for (const platform of ["windows", "linux"] as const) {
			expect(
				isTerminalLinkGesture({ ...pointer, ctrlKey: true }, platform),
			).toBe(true);
			expect(
				isTerminalLinkGesture({ ...pointer, metaKey: true }, platform),
			).toBe(false);
		}
	});

	it("holds the modifier without a button, with or without Shift", () => {
		const keys = { metaKey: false, ctrlKey: false, altKey: false };
		expect(isTerminalLinkModifier({ ...keys, metaKey: true }, "macos")).toBe(
			true,
		);
		expect(isTerminalLinkModifier({ ...keys, ctrlKey: true }, "linux")).toBe(
			true,
		);
		expect(isTerminalLinkModifier({ ...keys, ctrlKey: true }, "macos")).toBe(
			false,
		);
		expect(
			isTerminalLinkModifier({ ...keys, metaKey: true, altKey: true }, "macos"),
		).toBe(false);
		expect(isTerminalLinkModifier(keys, "windows")).toBe(false);
	});

	it("ignores plain, secondary-button and Alt clicks", () => {
		expect(isTerminalLinkGesture(pointer, "macos")).toBe(false);
		expect(
			isTerminalLinkGesture({ ...pointer, metaKey: true, button: 2 }, "macos"),
		).toBe(false);
		expect(
			isTerminalLinkGesture(
				{ ...pointer, metaKey: true, altKey: true },
				"macos",
			),
		).toBe(false);
	});

	it("accepts only unmodified primary clicks for plainClickLinks", () => {
		expect(isPlainTerminalLinkGesture(pointer)).toBe(true);
		expect(isPlainTerminalLinkGesture({ ...pointer, button: 2 })).toBe(false);
		expect(isPlainTerminalLinkGesture({ ...pointer, metaKey: true })).toBe(
			false,
		);
		expect(isPlainTerminalLinkGesture({ ...pointer, ctrlKey: true })).toBe(
			false,
		);
		expect(isPlainTerminalLinkGesture({ ...pointer, altKey: true })).toBe(
			false,
		);
	});
});

describe("terminal link destinations", () => {
	const path = { kind: "path", path: "src/a.ts", start: 0, end: 8 } as const;
	const context: FileLocationContext = {
		backend: { source: "local" },
		workingDirectory: "/repo",
	};
	const opened = { external: false };

	it("opens a path in the file viewer on the pane's backend at its line", () => {
		expect(
			terminalLinkDestination({ ...path, line: 9, column: 2 }, context, opened),
		).toEqual({
			kind: "file",
			target: { path: "/repo/src/a.ts", source: "local" },
			reveal: { line: 9, column: 2 },
		});
		expect(
			terminalLinkDestination(
				path,
				{ ...context, backend: { source: "ssh", hostId: "h1" } },
				opened,
			),
		).toEqual({
			kind: "file",
			target: { path: "/repo/src/a.ts", source: "ssh", hostId: "h1" },
		});
	});

	it("sends URLs, and local paths with Shift, to the operating system", () => {
		expect(
			terminalLinkDestination(
				{ kind: "url", url: "https://example.com/", start: 0, end: 20 },
				context,
				opened,
			),
		).toEqual({ kind: "external_url", url: "https://example.com/" });
		expect(terminalLinkDestination(path, context, { external: true })).toEqual({
			kind: "external_path",
			path: "/repo/src/a.ts",
		});
		expect(
			terminalLinkDestination(
				path,
				{ ...context, backend: { source: "ssh", hostId: "h1" } },
				{ external: true },
			),
		).toMatchObject({ kind: "file" });
	});

	it("opens a machine-local address printed on an SSH Host in that Host's Browser", () => {
		const ssh: FileLocationContext = {
			...context,
			backend: { source: "ssh", hostId: "h1" },
		};
		const url = (value: string) =>
			({ kind: "url", url: value, start: 0, end: value.length }) as const;
		for (const address of [
			"http://localhost:5173/",
			"http://127.0.0.1:8080/api",
			"http://0.0.0.0:8000/docs",
		]) {
			expect(terminalLinkDestination(url(address), ssh, opened)).toEqual({
				kind: "host_browser",
				url: address,
				hostId: "h1",
			});
		}
		// Another machine's address, a local pane, Shift and a nested hop keep
		// going to the operating system.
		expect(
			terminalLinkDestination(url("https://example.com/"), ssh, opened),
		).toEqual({ kind: "external_url", url: "https://example.com/" });
		expect(
			terminalLinkDestination(url("http://localhost:5173/"), context, opened),
		).toEqual({ kind: "external_url", url: "http://localhost:5173/" });
		expect(
			terminalLinkDestination(url("http://localhost:5173/"), ssh, {
				external: true,
			}),
		).toEqual({ kind: "external_url", url: "http://localhost:5173/" });
	});

	it("opens a path on a network share only from a folder on that share", () => {
		const at = (path: string, workingDirectory?: string, external = false) => {
			const link = terminalTextLinkAt(`see ${path} now`, 8);
			if (!link) throw new Error(`no link in ${path}`);
			return terminalLinkDestination(
				link,
				{ backend: { source: "local" }, workingDirectory },
				{ external },
			);
		};
		const path = "\\\\server\\share\\a.csv";
		for (const written of [path, "//server/share/a.csv"]) {
			for (const folder of [
				undefined,
				"C:\\repo",
				"/repo",
				"\\\\server\\other",
			]) {
				expect(at(written, folder)).toBeNull();
				expect(at(written, folder, true)).toBeNull();
			}
			const folder = "\\\\server\\share\\repo";
			expect(at(written, folder)).toEqual({
				kind: "file",
				target: { path, source: "local" },
			});
			expect(at(written, folder, true)).toEqual({
				kind: "external_path",
				path,
			});
		}
	});

	it("does not open a relative path without a folder", () => {
		expect(
			terminalLinkDestination(
				path,
				{ ...context, workingDirectory: undefined },
				opened,
			),
		).toBeNull();
	});
});
