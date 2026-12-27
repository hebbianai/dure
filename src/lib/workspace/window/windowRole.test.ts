// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
	currentWindowRole,
	type WindowRole,
	windowRoleUrl,
} from "./windowRole";

function search(url: string): string {
	return new URL(url, "http://localhost/").search;
}

afterEach(() => window.history.replaceState(null, "", "/"));

describe("window role", () => {
	it("reads the main window from a URL that names no role", () => {
		expect(currentWindowRole("")).toEqual({ kind: "main" });
		expect(currentWindowRole("?qaWindowSmokeController=1")).toEqual({
			kind: "main",
		});
		expect(currentWindowRole("?desktop=&popout=")).toEqual({ kind: "main" });
	});

	it.each<[string, WindowRole]>([
		["?desktop=desk-2", { kind: "desktop", desktopId: "desk-2" }],
		// As the native app writes a full window's page (src-tauri full_window.rs).
		["?desktop=a+b%26c%3Dd", { kind: "desktop", desktopId: "a b&c=d" }],
		["?popout=desk-3", { kind: "popout", desktopId: "desk-3" }],
		["?diff=agent-1", { kind: "diff", agentId: "agent-1" }],
		["?panel=source-control", { kind: "panel", panel: "source-control" }],
		["?panel=presentation", { kind: "panel", panel: "presentation" }],
		[
			"?sessionWindow=agent-1",
			{
				kind: "sessionWindow",
				agentId: "agent-1",
				source: { windowLabel: "main" },
			},
		],
		[
			"?sessionWindow=agent-2&sourceWindow=win-workspace-2&sourcePane=desktop-2%3Aagent%3Aagent-2",
			{
				kind: "sessionWindow",
				agentId: "agent-2",
				source: {
					windowLabel: "win-workspace-2",
					paneOwnerId: "desktop-2:agent:agent-2",
				},
			},
		],
		// As the native side opens the quick message box (#3098).
		["?quickMessage=1", { kind: "quickMessage" }],
	])("reads %s", (url, role) => {
		expect(currentWindowRole(url)).toEqual(role);
	});

	it("takes the role the entry point renders when a URL names several", () => {
		expect(currentWindowRole("?desktop=d&diff=a&popout=p&panel=x").kind).toBe(
			"panel",
		);
		expect(currentWindowRole("?desktop=d&diff=a&popout=p").kind).toBe("popout");
		expect(currentWindowRole("?desktop=d&diff=a&sessionWindow=s").kind).toBe(
			"sessionWindow",
		);
		expect(currentWindowRole("?desktop=d&diff=a").kind).toBe("diff");
	});

	it("reads this window's URL by default", () => {
		window.history.replaceState(null, "", "/?popout=desk-4");
		expect(currentWindowRole()).toEqual({
			kind: "popout",
			desktopId: "desk-4",
		});
	});

	it.each<[WindowRole, string]>([
		[{ kind: "main" }, "index.html"],
		[{ kind: "desktop", desktopId: "desk-2" }, "index.html?desktop=desk-2"],
		[{ kind: "popout", desktopId: "desk-3" }, "index.html?popout=desk-3"],
		[{ kind: "diff", agentId: "agent-1" }, "index.html?diff=agent-1"],
		[
			{ kind: "panel", panel: "source-control" },
			"index.html?panel=source-control",
		],
		[
			{
				kind: "sessionWindow",
				agentId: "agent-1",
				source: { windowLabel: "main" },
			},
			"index.html?sessionWindow=agent-1&sourceWindow=main",
		],
		[
			{
				kind: "sessionWindow",
				agentId: "agent-2",
				source: {
					windowLabel: "win-workspace-2",
					paneOwnerId: "desktop-2:agent:agent-2",
				},
			},
			"index.html?sessionWindow=agent-2&sourceWindow=win-workspace-2&sourcePane=desktop-2%3Aagent%3Aagent-2",
		],
		[{ kind: "quickMessage" }, "index.html?quickMessage=1"],
	])("opens %o at a URL that reads back the same role", (role, url) => {
		expect(windowRoleUrl(role)).toBe(url);
		expect(currentWindowRole(search(url))).toEqual(role);
	});
});
