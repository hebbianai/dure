import { describe, expect, it } from "vitest";
import {
	APP_IDENTITY_PATH_SENTINEL,
	macosAccessibilityEra,
	macosAccessibilityPresentation,
	parseMacosVersion,
	splitAppIdentitySegments,
} from "@/lib/settings/macosAccessibility";

describe("parseMacosVersion", () => {
	it("parses major.minor.patch and major.minor strings", () => {
		expect(parseMacosVersion("15.4.1")).toEqual({ major: 15, minor: 4 });
		expect(parseMacosVersion("26.5")).toEqual({ major: 26, minor: 5 });
		expect(parseMacosVersion("27.0.1")).toEqual({ major: 27, minor: 0 });
		expect(parseMacosVersion("27.3")).toEqual({ major: 27, minor: 3 });
		expect(parseMacosVersion("27")).toEqual({ major: 27, minor: 0 });
	});

	it("returns null for absent or malformed versions", () => {
		expect(parseMacosVersion(null)).toBeNull();
		expect(parseMacosVersion(undefined)).toBeNull();
		expect(parseMacosVersion("")).toBeNull();
		expect(parseMacosVersion("macOS 27.3")).toBeNull();
	});
});

describe("macosAccessibilityEra", () => {
	it.each([
		[null, "legacy"],
		[undefined, "legacy"],
		["15.2.0", "legacy"],
		["26.5.1", "legacy"],
		["27.0", "v27_0"],
		["27.0.1", "v27_0"],
		["27.2.9", "v27_0"],
		["27.3", "v27_3"],
		["27.3.1", "v27_3"],
		["28.0.0", "v27_3"],
	] as const)("maps %j to %s", (version, expected) => {
		expect(macosAccessibilityEra(version)).toBe(expected);
	});
});

describe("macosAccessibilityPresentation", () => {
	it("shows scope disclosure without single-app or Recently Requested hints before allowing on macOS 26 and 27.0", () => {
		for (const [version, labelKey] of [
			["26.5.0", "settings.macosPerms.accessibility.label"],
			["27.0.1", "settings.macosPerms.accessibility.v27.label"],
		] as const) {
			expect(macosAccessibilityPresentation(version, false)).toEqual({
				era: version.startsWith("27") ? "v27_0" : "legacy",
				labelKey,
				allowedBadgeKey: "settings.permissions.allowed",
				scopeBeforeAllowKey: "settings.macosPerms.accessibility.scopeBeforeAllow",
				findHintKey: null,
			});
		}
	});

	it("shows the 27.3 label, single-app scope disclosure and Recently Requested hint before allowing", () => {
		expect(macosAccessibilityPresentation("27.3.0", false)).toEqual({
			era: "v27_3",
			labelKey: "settings.macosPerms.accessibility.v273.label",
			allowedBadgeKey: "settings.macosPerms.accessibility.allowedSomeOrAll",
			scopeBeforeAllowKey: "settings.macosPerms.accessibility.scopeBeforeAllow273",
			findHintKey: "settings.macosPerms.accessibility.findIn273",
		});
	});

	it("hides pre-allow notes once allowed and uses the some-or-all badge on 27.3+", () => {
		expect(macosAccessibilityPresentation("27.3.0", true)).toEqual({
			era: "v27_3",
			labelKey: "settings.macosPerms.accessibility.v273.label",
			allowedBadgeKey: "settings.macosPerms.accessibility.allowedSomeOrAll",
			scopeBeforeAllowKey: null,
			findHintKey: null,
		});
		expect(macosAccessibilityPresentation("27.0.1", true)).toEqual({
			era: "v27_0",
			labelKey: "settings.macosPerms.accessibility.v27.label",
			allowedBadgeKey: "settings.permissions.allowed",
			scopeBeforeAllowKey: null,
			findHintKey: null,
		});
	});

	it("omits pre-allow notes when status is unknown or not loaded yet", () => {
		expect(macosAccessibilityPresentation(undefined, undefined)).toEqual({
			era: "legacy",
			labelKey: "settings.macosPerms.accessibility.label",
			allowedBadgeKey: "settings.permissions.allowed",
			scopeBeforeAllowKey: null,
			findHintKey: null,
		});
		expect(macosAccessibilityPresentation("27.3.0", null)).toEqual({
			era: "v27_3",
			labelKey: "settings.macosPerms.accessibility.v273.label",
			allowedBadgeKey: "settings.macosPerms.accessibility.allowedSomeOrAll",
			scopeBeforeAllowKey: null,
			findHintKey: null,
		});
	});
});

describe("splitAppIdentitySegments", () => {
	it("separates prose, the bundle path and the dure diagnostics command", () => {
		const template = `These permissions belong to ${APP_IDENTITY_PATH_SENTINEL} (Dure 0.3.96). Run dure diagnostics in the session.`;
		expect(splitAppIdentitySegments(template, "/Applications/Dure.app")).toEqual([
			{ kind: "text", value: "These permissions belong to " },
			{ kind: "path", value: "/Applications/Dure.app" },
			{ kind: "text", value: " (Dure 0.3.96). Run " },
			{ kind: "code", value: "dure diagnostics" },
			{ kind: "text", value: " in the session." },
		]);
	});

	it("keeps a path containing the command text intact as a single path segment", () => {
		const template = `Path: ${APP_IDENTITY_PATH_SENTINEL}; run dure diagnostics.`;
		expect(splitAppIdentitySegments(template, "/tmp/dure diagnostics/Dure.app")).toEqual([
			{ kind: "text", value: "Path: " },
			{ kind: "path", value: "/tmp/dure diagnostics/Dure.app" },
			{ kind: "text", value: "; run " },
			{ kind: "code", value: "dure diagnostics" },
			{ kind: "text", value: "." },
		]);
	});
});
