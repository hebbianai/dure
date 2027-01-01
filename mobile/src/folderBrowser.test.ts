import { describe, expect, it } from "vitest";
import { displayPath, folderName, pathRows } from "./folderBrowser";

describe("folder browser paths", () => {
	it("shows the home-relative path from the Figma flow", () => {
		expect(displayPath("/Users/me", "/Users/me/dev/HebbianIDE")).toBe(
			"~/dev/HebbianIDE",
		);
		expect(folderName("/Users/me/dev/HebbianIDE/")).toBe("HebbianIDE");
	});

	it("keeps every open ancestor and selects only the current folder", () => {
		expect(pathRows("/Users/me", "/Users/me/dev/app")).toEqual([
			{ label: "~", path: "/Users/me", depth: 0, selected: false },
			{ label: "dev", path: "/Users/me/dev", depth: 1, selected: false },
			{ label: "app", path: "/Users/me/dev/app", depth: 2, selected: true },
		]);
		expect(pathRows("/Users/me", "/Users/me")).toEqual([
			{ label: "~", path: "/Users/me", depth: 0, selected: true },
		]);
	});

	it("takes the folders of a computer that runs Windows apart", () => {
		const home = "C:\\Users\\me";
		expect(displayPath(home, `${home}\\dev\\app`)).toBe("~\\dev\\app");
		expect(folderName(`${home}\\dev\\app`)).toBe("app");
		expect(pathRows(home, `${home}\\dev\\app`)).toEqual([
			{ label: "~", path: home, depth: 0, selected: false },
			{ label: "dev", path: `${home}\\dev`, depth: 1, selected: false },
			{ label: "app", path: `${home}\\dev\\app`, depth: 2, selected: true },
		]);
	});

	it("keeps a backslash in a name elsewhere, and a folder beside the home folder apart", () => {
		expect(folderName("/Users/me/dev\\app")).toBe("dev\\app");
		expect(pathRows("/Users/me", "/Users/me/dev\\app").map((row) => row.label)).toEqual(["~", "dev\\app"]);
		expect(displayPath("/Users/me", "/Users/menu/app")).toBe("/Users/menu/app");
		expect(displayPath("/", "/app")).toBe("/app");
		expect(displayPath("C:\\Users\\me", "C:\\Users\\menu")).toBe("C:\\Users\\menu");
	});
});
