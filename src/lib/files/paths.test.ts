import { describe, expect, it } from "vitest";
import {
	foldersAbove,
	isAbsolutePath,
	normalizeSlashPath,
	pathBasename,
	pathInFolder,
	pathKey,
	pathKeyInFolder,
	pathLastFolders,
	pathParts,
	pathParentName,
	trimTrailingSlash,
	withoutTrailingSlash,
} from "./paths";

describe("pathBasename", () => {
	it("trailing slash·빈 세그먼트를 무시하고 마지막 이름을 돌려준다", () => {
		expect(pathBasename("/a/b/c")).toBe("c");
		expect(pathBasename("/a/b/c///")).toBe("c");
		expect(pathBasename("worktree")).toBe("worktree");
	});

	it("세그먼트가 없으면 fallback(기본: 원본)이다", () => {
		expect(pathBasename("///")).toBe("///");
		expect(pathBasename("///", "")).toBe("");
		expect(pathBasename("", "unknown")).toBe("unknown");
	});
});

describe("a Windows path", () => {
	it("is named by its last folder, written either way", () => {
		expect(pathBasename("C:\\work\\app\\")).toBe("app");
		expect(pathBasename("C:/work/app")).toBe("app");
		expect(pathBasename("\\\\server\\share\\app")).toBe("app");
		expect(pathParentName("C:\\work\\app")).toBe("work");
		expect(pathLastFolders("C:\\dev\\work\\app")).toBe("work/app");
	});

	it("is the same folder in every spelling", () => {
		const key = pathKey("C:\\Work\\App");
		for (const path of ["C:/Work/App", "c:\\work\\app\\", "\\\\?\\C:\\Work\\App"]) {
			expect(pathKey(path)).toBe(key);
		}
		expect(pathKey("\\\\?\\UNC\\server\\share")).toBe(pathKey("\\\\server\\share"));
		// Git writes a share with slashes.
		expect(pathKey("//Server/Share/App")).toBe(pathKey("\\\\server\\share\\app"));
		expect(pathKey("C:\\Work\\App2")).not.toBe(key);
		expect(pathKey("/Work/App/")).toBe("/Work/App");
		expect(pathKey("/work/odd\\")).toBe("/work/odd\\");
		expect(pathKey("/")).toBe("/");
	});

	it("keeps the root of a drive", () => {
		expect(withoutTrailingSlash("C:\\")).toBe("C:\\");
		expect(withoutTrailingSlash("C:/")).toBe("C:/");
		expect(withoutTrailingSlash("C:\\\\")).toBe("C:\\");
		expect(withoutTrailingSlash("\\\\?\\C:\\")).toBe("\\\\?\\C:\\");
		expect(withoutTrailingSlash("\\\\?\\C:/")).toBe("\\\\?\\C:/");
		expect(withoutTrailingSlash("C:\\work\\")).toBe("C:\\work");
		expect(withoutTrailingSlash("C:/work/")).toBe("C:/work");
		expect(withoutTrailingSlash("/work/odd\\")).toBe("/work/odd\\");
		expect(isAbsolutePath("/repo")).toBe(true);
		expect(isAbsolutePath("C:\\repo")).toBe(true);
		expect(isAbsolutePath("C:/repo")).toBe(true);
		expect(isAbsolutePath("\\\\server\\share\\repo")).toBe(true);
		expect(isAbsolutePath("C:relative")).toBe(false);
		expect(isAbsolutePath("relative/path")).toBe(false);
	});

	it("is taken apart into its names, which put together are the path", () => {
		const apart = (path: string) => pathParts(path).map(({ name, separator }) => `${name}${separator}`);
		expect(apart("C:\\work\\My app\\src/a.ts")).toEqual(["C:\\", "work\\", "My app\\", "src/", "a.ts"]);
		expect(apart("\\\\server\\share")).toEqual(["\\", "\\", "server\\", "share"]);
		expect(apart("/work/odd\\name")).toEqual(["/", "work/", "odd\\name"]);
		expect(apart("src/a\\b.ts")).toEqual(["src/", "a\\b.ts"]);
	});

	it("is told from a name that holds a backslash", () => {
		expect(pathBasename("/work/odd\\name")).toBe("odd\\name");
	});
});

describe("folder containment", () => {
	it.each([
		["c:/work/APP", "C:\\Work\\App\\", true],
		["C:\\Work\\App\\src", "c:/work/app", true],
		["\\\\?\\C:\\Work\\App", "C:/work/app", true],
		["C:/work/app/src", "\\\\?\\C:\\Work\\App", true],
		["C:\\work\\app2", "C:\\work\\app", false],
		["c:/", "C:\\", true],
		["C:/Work/App", "C:\\", true],
		["D:\\Work", "C:\\", false],
		["\\\\?\\UNC\\Server\\Share\\App", "//server/share", true],
		["//SERVER/Share/App/src", "\\\\server\\share\\app\\", true],
		["\\\\server\\share2", "//server/share", false],
		["", "", false],
		["", "/work", false],
		["/work", "", false],
		["/", "/", true],
		["/work/app", "/", true],
		["relative/path", "/", false],
		["C:\\Work", "/", false],
		["//server/share", "/", false],
		["\\\\?\\UNC\\server\\share\\app", "/", false],
		["/Work/App", "/work/app", false],
		["/work/app\\sub", "/work/app", false],
		["/work/odd\\name/sub", "/work/odd\\name", true],
	])("checks %j against %j with paths and keys", (path, folder, expected) => {
		expect(pathInFolder(path, folder)).toBe(expected);
		expect(pathKeyInFolder(pathKey(path), pathKey(folder))).toBe(expected);
	});
});

describe("normalizeSlashPath", () => {
	it("백슬래시 통일 + trailing 제거, 루트는 '/'로 남는다", () => {
		expect(normalizeSlashPath("C:\\repo\\dure\\")).toBe("C:/repo/dure");
		expect(normalizeSlashPath("/a/b///")).toBe("/a/b");
		expect(normalizeSlashPath("/")).toBe("/");
		expect(normalizeSlashPath("")).toBe("/");
	});
});

describe("trimTrailingSlash", () => {
	it("trim 후 trailing 제거하되 '/'는 보존한다 — cwd 소유 판정 계약", () => {
		expect(trimTrailingSlash("  /a/b/ ")).toBe("/a/b");
		expect(trimTrailingSlash("/")).toBe("/");
		expect(trimTrailingSlash("/a")).toBe("/a");
	});
});

describe("foldersAbove", () => {
	it.each([
		["/repo/a/b", ["/repo/a", "/repo"]],
		["/repo", []],
		["/", []],
		["/repo/back\\slash/b", ["/repo/back\\slash", "/repo"]],
		["C:\\repo\\a\\b", ["C:\\repo\\a", "C:\\repo"]],
		["C:\\repo", []],
		["\\\\server\\share\\a\\b", ["\\\\server\\share\\a"]],
		["\\\\?\\C:\\repo\\a", ["\\\\?\\C:\\repo"]],
		["relative/a", []],
	])("lists the folders of %s nearest first, without the root", (path, above) => {
		expect(foldersAbove(path)).toEqual(above);
	});
});

describe("pathParentName", () => {
	it("names the folder above the last segment, ignoring a trailing slash", () => {
		expect(pathParentName("/work/dure/src")).toBe("dure");
		expect(pathParentName("/work/dure/src/")).toBe("dure");
	});

	it("is empty when there is no parent segment", () => {
		expect(pathParentName("/dure")).toBe("");
		expect(pathParentName("dure")).toBe("");
		expect(pathParentName("")).toBe("");
	});
});
