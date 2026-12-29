/** macOS privacy naming era for the Accessibility / Protection Override row. */
export type MacosAccessibilityEra = "legacy" | "v27_0" | "v27_3";

export interface MacosAccessibilityPresentation {
	era: MacosAccessibilityEra;
	labelKey:
		| "settings.macosPerms.accessibility.label"
		| "settings.macosPerms.accessibility.v27.label"
		| "settings.macosPerms.accessibility.v273.label";
	/** Status badge when AXIsProcessTrusted() is true. On macOS 27.3+ that API
	 *  returns true for both whole-Mac override and chosen-apps-only access, so
	 *  we report what is actually known without probing another app. */
	allowedBadgeKey:
		| "settings.permissions.allowed"
		| "settings.macosPerms.accessibility.allowedSomeOrAll";
	/** Plain-word scope disclosure shown before the person allows access. */
	scopeBeforeAllowKey:
		| "settings.macosPerms.accessibility.scopeBeforeAllow"
		| "settings.macosPerms.accessibility.scopeBeforeAllow273"
		| null;
	/** Where Dure appears in System Settings on macOS 27.3+ before it is added. */
	findHintKey: "settings.macosPerms.accessibility.findIn273" | null;
}

/** Parses major and minor components from a macOS product version such as "27.3.0" or "27.0.1". */
export function parseMacosVersion(
	version: string | null | undefined,
): { major: number; minor: number } | null {
	if (!version) return null;
	const match = /^(\d+)(?:\.(\d+))?(?:\.\d+)?$/.exec(version.trim());
	if (!match) return null;
	return {
		major: Number(match[1]),
		minor: match[2] === undefined ? 0 : Number(match[2]),
	};
}

/** Classifies the macOS version into its Accessibility System Settings naming era:
 *  - up to 26 (or unknown): "Accessibility"
 *  - 27.0 through 27.2: "Device Control and Data Access"
 *  - 27.3 and later: "System & App Protection Override" */
export function macosAccessibilityEra(
	version: string | null | undefined,
): MacosAccessibilityEra {
	const parsed = parseMacosVersion(version);
	if (!parsed || parsed.major < 27) return "legacy";
	if (parsed.major === 27 && parsed.minor < 3) return "v27_0";
	return "v27_3";
}

/** Row label, badge, scope disclosure and System Settings hint for the
 *  Accessibility / Protection Override permission on the running macOS. */
export function macosAccessibilityPresentation(
	version: string | null | undefined,
	status: boolean | null | undefined,
): MacosAccessibilityPresentation {
	const era = macosAccessibilityEra(version);
	const labelKey =
		era === "v27_3"
			? "settings.macosPerms.accessibility.v273.label"
			: era === "v27_0"
				? "settings.macosPerms.accessibility.v27.label"
				: "settings.macosPerms.accessibility.label";
	const allowedBadgeKey =
		era === "v27_3"
			? "settings.macosPerms.accessibility.allowedSomeOrAll"
			: "settings.permissions.allowed";
	const beforeAllow = status === false;
	const scopeBeforeAllowKey = beforeAllow
		? era === "v27_3"
			? "settings.macosPerms.accessibility.scopeBeforeAllow273"
			: "settings.macosPerms.accessibility.scopeBeforeAllow"
		: null;
	const findHintKey =
		beforeAllow && era === "v27_3"
			? "settings.macosPerms.accessibility.findIn273"
			: null;
	return {
		era,
		labelKey,
		allowedBadgeKey,
		scopeBeforeAllowKey,
		findHintKey,
	};
}

export type AppIdentitySegment =
	| { kind: "text"; value: string }
	| { kind: "path"; value: string }
	| { kind: "code"; value: string };

export const APP_IDENTITY_PATH_SENTINEL = "\u0000";
const DIAGNOSTICS_COMMAND = "dure diagnostics";

/** Splits a localized app-identity sentence (with `APP_IDENTITY_PATH_SENTINEL`
 *  in the `{path}` slot) into plain text, the bundle path, and the literal
 *  `dure diagnostics` command so prose wraps between words, paths break only
 *  after `/`, and the command stays whole in code type. */
export function splitAppIdentitySegments(
	formattedWithSentinel: string,
	path: string,
): AppIdentitySegment[] {
	const out: AppIdentitySegment[] = [];
	const chunks = formattedWithSentinel.split(APP_IDENTITY_PATH_SENTINEL);
	for (let i = 0; i < chunks.length; i += 1) {
		if (i > 0) out.push({ kind: "path", value: path });
		const parts = chunks[i].split(DIAGNOSTICS_COMMAND);
		for (let j = 0; j < parts.length; j += 1) {
			if (j > 0) out.push({ kind: "code", value: DIAGNOSTICS_COMMAND });
			if (parts[j]) out.push({ kind: "text", value: parts[j] });
		}
	}
	return out;
}
