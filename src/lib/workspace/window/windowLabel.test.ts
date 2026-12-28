import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
	agentSessionWindowLabel,
	diffWindowLabel,
	FILE_PRESENTATION_WINDOW_LABEL,
	holdsPanes,
	popoutWindowLabel,
	popoutWindowSpaceId,
	presentingWindowLabel,
	SECONDARY_WINDOW_LABEL_PREFIX,
	secondaryWindowLabel,
	SOURCE_CONTROL_WINDOW_LABEL,
	spaceWindowAccepts,
	spaceWindowLabel,
} from "@/lib/workspace/window/windowLabel";

describe("workspace window labels", () => {
	it("derives one valid popout label from the Space identity", () => {
		expect(popoutWindowLabel("space-1")).toBe(
			`${SECONDARY_WINDOW_LABEL_PREFIX}popout-space-1`,
		);
	});

	it("reads the Space back from a popout window's label, and from no other", () => {
		expect(popoutWindowSpaceId(popoutWindowLabel("space-1"))).toBe("space-1");
		for (const label of [
			"main",
			"win-1798222615771-1",
			agentSessionWindowLabel("space-1"),
			"popout-space-1",
		])
			expect(popoutWindowSpaceId(label)).toBeUndefined();
	});

	it("knows the windows that show agents' panes, as the desktop does", () => {
		const desktop = readFileSync("src-tauri/src/full_window.rs", "utf8");
		for (const label of [popoutWindowLabel("x"), agentSessionWindowLabel("x")]) {
			expect(holdsPanes(label)).toBe(true);
			expect(desktop).toContain(`"${label.slice(0, -1)}"`);
		}
		for (const label of ["main", "win-1791187000000-0"]) {
			expect(holdsPanes(label)).toBe(true);
		}
		for (const label of ["win-source-control", "win-diff-agent-1", "win-presentation"]) {
			expect(holdsPanes(label)).toBe(false);
		}
	});

	it("rejects Space identities that cannot address a Tauri window", () => {
		expect(() => popoutWindowLabel("space:1")).toThrow(
			"invalid popout window label",
		);
	});

	it("lets a full desktop window present the normal Space it shows", () => {
		const normal = { id: "space-main" };
		const popout = { id: "space-popout", kind: "popout" as const };
		const tornOut = "win-1791187000000-0";

		expect(spaceWindowAccepts(normal, "main")).toBe(true);
		expect(spaceWindowAccepts(normal, tornOut)).toBe(true);
		expect(spaceWindowAccepts(normal, "win-popout-space-main")).toBe(false);
		expect(spaceWindowAccepts(popout, "win-popout-space-popout")).toBe(true);
		expect(spaceWindowAccepts(popout, "main")).toBe(false);
		expect(spaceWindowAccepts(popout, tornOut)).toBe(false);

		expect(presentingWindowLabel(normal, tornOut)).toBe(tornOut);
		expect(presentingWindowLabel(normal, "win-popout-space-x")).toBe("main");
		expect(presentingWindowLabel(popout, "main")).toBe(
			"win-popout-space-popout",
		);
	});

	it("derives one canonical label for every secondary window role", () => {
		expect(secondaryWindowLabel({ kind: "popout", desktopId: "space-1" })).toBe(
			popoutWindowLabel("space-1"),
		);
		expect(secondaryWindowLabel({ kind: "diff", agentId: "agent-1" })).toBe(
			diffWindowLabel("agent-1"),
		);
		expect(
			secondaryWindowLabel({ kind: "sessionWindow", agentId: "agent-1" }),
		).toBe(agentSessionWindowLabel("agent-1"));
		expect(secondaryWindowLabel({ kind: "sourceControl" })).toBe(
			SOURCE_CONTROL_WINDOW_LABEL,
		);
		expect(secondaryWindowLabel({ kind: "presentation" })).toBe(
			FILE_PRESENTATION_WINDOW_LABEL,
		);
	});

	it("maps every Space kind through the same window authority", () => {
		expect(spaceWindowLabel({ id: "space-main" })).toBe("main");
		expect(spaceWindowLabel({ id: "space-popout", kind: "popout" })).toBe(
			"win-popout-space-popout",
		);
	});
});
