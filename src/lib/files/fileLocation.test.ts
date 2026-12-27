import { describe, expect, it } from "vitest";
import {
	fileLocationFromHref,
	locatedFile,
	resolveFilePath,
	serverOfPath,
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
		"file://server/share/a.csv",
		"/data/a%00.csv",
		"/data/a%0A.csv",
	])("names no file in %j", (href) => {
		expect(fileLocationFromHref(href)).toBeNull();
	});
});

describe("the server a network path names", () => {
	it.each([
		["\\\\Files", "Files"],
		["\\\\files\\team\\a", "files"],
		["//files.example.com/team", "files.example.com"],
		["\\\\files@SSL\\team", "files@SSL"],
		["\\\\?\\UNC\\files\\team", "files"],
		["\\\\.\\UNC\\files", "files"],
		["\\??\\UNC\\files\\team", "files"],
	])("finds it in %s", (path, server) => {
		expect(serverOfPath(path)).toBe(server);
	});

	it.each(["", "\\\\", "\\\\?", "\\\\?\\", "\\\\?\\C:\\work", "C:\\work", "/work", "team"])(
		"finds none in %s",
		(path) => {
			expect(serverOfPath(path)).toBeUndefined();
		},
	);
});

describe("files on a network share", () => {
	const open = (path: string, workingDirectory?: string) =>
		locatedFile(
			{ path },
			{ backend: { source: "local" }, homeDirectory: "/", workingDirectory },
		)?.target.path;
	const openHref = (href: string, workingDirectory?: string) => {
		const location = fileLocationFromHref(href);
		return location ? open(location.path, workingDirectory) : undefined;
	};

	it.each([
		"\\\\server\\share\\a.csv",
		"//server/share/a.csv",
		"/\\server/share/a.csv",
		"\\\\?\\UNC\\server\\share\\a.csv",
		"\\\\.\\UNC\\server\\share\\a.csv",
		"/??/UNC/server/share/a.csv",
	])("opens %s from a folder on that share alone", (written) => {
		for (const folder of [
			undefined,
			"/",
			"/repo",
			"C:\\repo",
			"\\\\?\\C:\\repo",
			"\\\\server\\other\\repo",
			"\\\\other\\share\\repo",
			"\\\\?\\UNC\\server\\other\\repo",
		]) {
			expect(open(written, folder)).toBeUndefined();
			expect(openHref(encodeURI(written), folder)).toBeUndefined();
			expect(openHref(encodeURIComponent(written), folder)).toBeUndefined();
			expect(openHref(`file://${written}`, folder)).toBeUndefined();
		}
	});

	it("asks for the share once `.` and `..` are resolved", () => {
		for (const written of [
			"/./\\server\\share\\a.csv",
			"/a/../\\server\\share\\a.csv",
			"../../../\\server\\share\\a.csv",
			"%2E%2E/%2E%2E/%5Cserver/share/a.csv",
		]) {
			expect(openHref(written, "/repo")).toBeUndefined();
		}
	});

	it("opens a file on the share the working folder is on", () => {
		for (const folder of [
			"\\\\server\\share\\repo",
			"\\\\?\\UNC\\Server\\share\\repo",
			// Git's spelling.
			"//server/share/repo",
		]) {
			for (const written of [
				"\\\\server\\share\\a.csv",
				"//server/share/a.csv",
			]) {
				expect(open(written, folder)).toBe("\\\\server\\share\\a.csv");
			}
			expect(open("../a.csv", folder)).toMatch(/server\\share\\a\.csv$/i);
		}
	});

	it("takes no other name for the same server", () => {
		// The Kelvin sign's lower case is `k`.
		expect(
			open("\\\\\u212Aiosk\\share\\a.csv", "\\\\kiosk\\share\\repo"),
		).toBeUndefined();
		expect(open("\\\\?\\UNC\\?\\C:\\a.csv", "\\\\?\\C:\\repo")).toBeUndefined();
		expect(
			open("\\\\?\\GLOBALROOT\\b\\a.csv", "\\\\?\\GLOBALROOT\\a\\repo"),
		).toBeUndefined();
	});

	it("opens a file on a drive in Windows' long form", () => {
		for (const folder of ["C:\\repo", "\\\\?\\C:\\repo"]) {
			expect(open("\\\\?\\C:\\repo\\src\\main.rs", folder)).toBe(
				"\\\\?\\C:\\repo\\src\\main.rs",
			);
		}
		expect(open("../../../a.ts", "\\\\?\\C:\\repo")).toBe("\\\\?\\C:\\a.ts");
	});

	it("resolves a relative path from the root folder", () => {
		expect(open("etc/hosts.txt", "/")).toBe("/etc/hosts.txt");
		expect(open("a.txt", "C:\\")).toBe("C:\\a.txt");
	});
});
