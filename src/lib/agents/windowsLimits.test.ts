import { expect, it } from "vitest";
import { keepsToSystemLogin } from "./windowsLimits";

it("keeps every provider to its own login on Windows alone", () => {
	for (const provider of ["claude", "codex", "antigravity"] as const) {
		expect(keepsToSystemLogin(provider, "windows")).toBe(true);
		expect(keepsToSystemLogin(provider, "macos")).toBe(false);
	}
});
