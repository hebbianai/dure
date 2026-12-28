import { expect, it } from "vitest";
import { cannotRunHere, keepsToSystemLogin } from "./windowsLimits";

const HERE = { hostId: null };

it("keeps a Codex agent off this Windows computer, not off a server or a cloud", () => {
	expect(cannotRunHere("codex", HERE, "windows")).toContain("Codex");
	expect(cannotRunHere("codex", { hostId: "server" }, "windows")).toBeUndefined();
	expect(
		cannotRunHere("codex", { hostId: null, cloud: { kind: "cloud" } }, "windows"),
	).toBeUndefined();
	expect(cannotRunHere("claude", HERE, "windows")).toBeUndefined();
	for (const platform of ["macos", "linux"] as const)
		expect(cannotRunHere("codex", HERE, platform)).toBeUndefined();
});

it("keeps every provider to its own login on Windows alone", () => {
	for (const provider of ["claude", "codex", "antigravity"] as const) {
		expect(keepsToSystemLogin(provider, "windows")).toBe(true);
		expect(keepsToSystemLogin(provider, "macos")).toBe(false);
	}
});
