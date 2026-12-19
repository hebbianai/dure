import { describe, expect, it } from "vitest";
import {
	fileLocationFromHref,
	locatedFile,
	resolveFilePath,
} from "@/lib/files/fileLocation";

describe("file paths on the machine that names them", () => {
	const local = { backend: { source: "local" as const } };
	const remote = { backend: { source: "ssh" as const, hostId: "h1" } };

	it("resolves relative paths against the working folder", () => {
		expect(
			resolveFilePath("../lib/a.ts", {
				...local,
				workingDirectory: "/repo/src/app/",
			}),
		).toBe("/repo/src/lib/a.ts");
		expect(
			resolveFilePath("./a.ts", { ...local, workingDirectory: "C:\\repo" }),
		).toBe("C:\\repo\\a.ts");
		expect(resolveFilePath("a.ts", local)).toBeNull();
		expect(resolveFilePath("/a/./b//c.ts", local)).toBe("/a/b/c.ts");
	});

	it("expands ~/ with the local home and leaves it to an SSH Host's shell", () => {
		expect(
			resolveFilePath("~/n.md", { ...local, homeDirectory: "/Users/me" }),
		).toBe("/Users/me/n.md");
		expect(resolveFilePath("~/n.md", local)).toBeNull();
		expect(resolveFilePath("~/n.md", remote)).toBe("~/n.md");
	});

	it("keeps a working folder under an SSH Host's home", () => {
		for (const workingDirectory of ["~/project", "~"]) {
			expect(
				resolveFilePath("out/a.csv", { ...remote, workingDirectory }),
			).toBe(`${workingDirectory}/out/a.csv`);
		}
	});

	it("places a file on that machine, at its line", () => {
		expect(
			locatedFile(
				{ path: "src/a.ts", line: 9, column: 2 },
				{ ...remote, workingDirectory: "/repo" },
			),
		).toEqual({
			target: { path: "/repo/src/a.ts", source: "ssh", hostId: "h1" },
			reveal: { line: 9, column: 2 },
		});
		expect(locatedFile({ path: "/data/report.csv" }, local)).toEqual({
			target: { path: "/data/report.csv", source: "local" },
		});
		expect(locatedFile({ path: "a.ts" }, local)).toBeNull();
	});
});

describe("files a Markdown link names", () => {
	it.each([
		["/data/report.csv", { path: "/data/report.csv" }],
		["out/report.csv", { path: "out/report.csv" }],
		["../Makefile", { path: "../Makefile" }],
		["~/notes.md", { path: "~/notes.md" }],
		["file:///data/report.csv", { path: "/data/report.csv" }],
		["C:\\data\\report.csv", { path: "C:\\data\\report.csv" }],
		["file:///C:/data/report.csv", { path: "C:/data/report.csv" }],
	])("reads %s", (href, location) => {
		expect(fileLocationFromHref(href)).toEqual(location);
	});

	it.each([
		["src/a.ts:12", { path: "src/a.ts", line: 12 }],
		["a.ts:12:3", { path: "a.ts", line: 12, column: 3 }],
		["src/a.ts#L12", { path: "src/a.ts", line: 12 }],
		["/repo/a.ts#L12C3", { path: "/repo/a.ts", line: 12, column: 3 }],
		["src/a.ts#L12-L20", { path: "src/a.ts", line: 12 }],
		["C:\\repo\\a.ts:12", { path: "C:\\repo\\a.ts", line: 12 }],
		["docs/guide.md#install", { path: "docs/guide.md" }],
	])("reads the line of %s", (href, location) => {
		expect(fileLocationFromHref(href)).toEqual(location);
	});

	it("decodes what Markdown escapes in a destination", () => {
		expect(
			fileLocationFromHref("/data/Q3%20report%20%231.csv"),
		).toEqual({ path: "/data/Q3 report #1.csv" });
		expect(fileLocationFromHref("/data/100%.csv")).toEqual({
			path: "/data/100%.csv",
		});
	});

	it.each([
		"",
		"#install",
		"https://example.com/a.csv",
		"HTTP://example.com/a.csv",
		"mailto:me@example.com",
		"tel:5551234",
		"javascript:alert(1)",
		"vscode://file/repo/a.ts:12",
		// Another machine's share: opening one sends this person's login there.
		"//server/share/a.csv",
		"\\\\server\\share\\a.csv",
		"/\\server/share/a.csv",
		"file://server/share/a.csv",
		"file:////server/share/a.csv",
		"/data/a%00.csv",
		"/data/a%0A.csv",
	])("names no file in %j", (href) => {
		expect(fileLocationFromHref(href)).toBeNull();
	});
});
