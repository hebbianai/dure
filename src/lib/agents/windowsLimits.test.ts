import { expect, it } from "vitest";
import { keepsToSystemLogin } from "./windowsLimits";

it("lets only Codex have further accounts on Windows", () => {
	for (const provider of ["claude", "antigravity", "kimi"] as const) {
		expect(keepsToSystemLogin(provider, "windows")).toBe(true);
	}
	expect(keepsToSystemLogin("codex", "windows")).toBe(false);
	for (const provider of ["claude", "codex", "antigravity"] as const) {
		expect(keepsToSystemLogin(provider, "macos")).toBe(false);
	}
});
