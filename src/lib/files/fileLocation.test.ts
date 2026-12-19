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

	it("keeps `..` inside the shared folder a Windows project is in", () => {
		for (const share of ["\\\\server\\share", "\\\\?\\UNC\\server\\share"]) {
			expect(
				resolveFilePath("../../../other/data/a.csv", {
					...local,
					workingDirectory: `${share}\\project`,
				}),
			).toBe(`${share}\\other\\data\\a.csv`);
		}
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
		["file:///C:%5Cdata%5Creport.csv", { path: "C:\\data\\report.csv" }],
		["notes.org", { path: "notes.org" }],
		["www.example.com.conf", { path: "www.example.com.conf" }],
		["System.Net/Http.cs:4", { path: "System.Net/Http.cs", line: 4 }],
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

	// Markdown escapes a destination, but leaves a `%` that two letters or
	// digits follow as it was written.
	it.each([
		["/data/Q3%20report%20%231.csv", "/data/Q3 report #1.csv"],
		["/data/100%.csv", "/data/100%.csv"],
		["/data/100%25.csv", "/data/100%.csv"],
		["/data/100%of%20total.csv", "/data/100%of total.csv"],
		["/data/50%de%ED%95%9C.csv", "/data/50%de한.csv"],
		["/data/%F0%9F%93%88.csv", "/data/📈.csv"],
		["C:%5Cdata%5C50%off.csv", "C:\\data\\50%off.csv"],
	])("decodes %s", (href, path) => {
		expect(fileLocationFromHref(href)).toEqual({ path });
	});

	it.each([
		["/repo/issue#12.md", "/repo/issue#12.md"],
		["/repo/Q3%20#1.csv", "/repo/Q3 #1.csv"],
		["/repo/C#.md", "/repo/C#.md"],
		["/repo/C#/a.md", "/repo/C#/a.md"],
		["/repo/guide.md#v1.2", "/repo/guide.md"],
		["/repo/a.ts#Foo.bar", "/repo/a.ts"],
		["/repo/README#usage", "/repo/README"],
		["/repo/guide.md#", "/repo/guide.md"],
	])("tells a heading from a name with # in %s", (href, path) => {
		expect(fileLocationFromHref(href)).toEqual({ path });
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
		// A folder has nothing to show in the file viewer.
		"/srv/acme/out/",
		"out/",
		"C:%5Cdata%5C",
		"127.0.0.1:3000",
		"127.0.0.1:3000/health",
		"example.com:8080",
		"example.com/docs/a.html",
		"www.example.com",
		// Not on the computer the agent runs on.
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

	it("leaves the computer the agent runs on in no spelling", () => {
		const share = "\\server\\share\\a.csv";
		const hrefs = [
			`/./${share}`,
			`/a/../${share}`,
			`../../../${share}`,
			`~/${share}`,
			`file:///./${share}`,
			`./${share}`,
			share,
			"/a/..//server/share/a.csv",
		].flatMap((href) => [href, encodeURI(href), href.replace(/[.]/g, "%2E")]);
		const opened = hrefs.flatMap((href) =>
			["/", "/repo", "C:\\repo", "~/repo"].flatMap((workingDirectory) => {
				const location = fileLocationFromHref(href);
				const file =
					location &&
					locatedFile(location, {
						backend: { source: "local" },
						homeDirectory: "/",
						workingDirectory,
					});
				return file ? [file.target.path] : [];
			}),
		);
		expect(opened.filter((path) => /^[\\/]{2}/.test(path))).toEqual([]);
	});
});
