import { expect, it } from "vitest";
import { keepsToSystemLogin } from "./windowsLimits";

it("lets only Codex and Claude have further accounts on Windows", () => {
	for (const provider of ["antigravity", "kimi"] as const) {
		expect(keepsToSystemLogin(provider, "windows")).toBe(true);
	}
	for (const provider of ["claude", "codex"] as const) {
		expect(keepsToSystemLogin(provider, "windows")).toBe(false);
	}
	for (const provider of ["claude", "codex", "antigravity"] as const) {
		expect(keepsToSystemLogin(provider, "macos")).toBe(false);
	}
});
