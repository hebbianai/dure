export type LanguagePreference = "auto" | "ko" | "en";
export type ResolvedLanguage = "ko" | "en";
export type NotificationPreference = "all" | "approvals" | "off";
type TerminalFontSize = 11 | 12 | 13 | 14 | 15;
export type ScrollSpeed = "slow" | "normal" | "fast";

export interface SettingsPreferences {
	readonly language: LanguagePreference;
	readonly notifications: NotificationPreference;
	readonly fontSize: TerminalFontSize;
	readonly scrollSpeed: ScrollSpeed;
	/** A tick on every tray key press. On by default: the row is a bare switch, with no other cue the feature exists. */
	readonly haptics: boolean;
	/**
	 * Face ID, a fingerprint or the passcode before an approval is answered.
	 * On by default: nobody goes looking for it in Settings (#3572). A phone
	 * with no passcode has nothing to ask with and answers without it
	 * (`ownerGate.ts`).
	 */
	readonly approvalBiometric: boolean;
	/**
	 * Phone alerts name the agent, its project and what it asks or said, read
	 * from the paired computer when the alert arrives. Off, they keep the
	 * generic text, on the lock screen too.
	 */
	readonly alertDetails: boolean;
}

const STORAGE_KEY = "hebbian.settings.v1";

/**
 * Written into every saved record. A record without it is from before
 * `approvalBiometric` was on by default (2). Those records carry `false`
 * whether or not the person chose it, so it reads as on until the next save;
 * from then on the record says what the person chose.
 */
const SETTINGS_VERSION = 2;

export const DEFAULT_SETTINGS_PREFERENCES = {
	language: "auto",
	notifications: "all",
	fontSize: 12,
	scrollSpeed: "normal",
	haptics: true,
	approvalBiometric: true,
	alertDetails: true,
} as const satisfies SettingsPreferences;

const SCROLL_SENSITIVITIES = {
	slow: 0.6,
	normal: 1,
	fast: 1.6,
} as const satisfies Readonly<Record<ScrollSpeed, number>>;

export function loadSettingsPreferences(
	storage: Pick<Storage, "getItem"> = localStorage,
): SettingsPreferences {
	let raw: string | null;
	try {
		raw = storage.getItem(STORAGE_KEY);
	} catch {
		return DEFAULT_SETTINGS_PREFERENCES;
	}
	if (!raw) return DEFAULT_SETTINGS_PREFERENCES;

	try {
		const parsed: unknown = JSON.parse(raw);
		return parseSettingsPreferences(parsed) ?? DEFAULT_SETTINGS_PREFERENCES;
	} catch {
		return DEFAULT_SETTINGS_PREFERENCES;
	}
}

export function saveSettingsPreferences(
	preferences: SettingsPreferences,
	storage: Pick<Storage, "setItem"> = localStorage,
): void {
	try {
		storage.setItem(STORAGE_KEY, JSON.stringify({ ...preferences, version: SETTINGS_VERSION }));
	} catch {
		return;
	}
}

/** Automatic is Korean on a Korean system and English everywhere else: the
 *  phone has no other catalog, and English reads for more people than Korean
 *  on a Japanese or Chinese phone (#1521). */
export function resolveSettingsLanguage(
	preference: LanguagePreference,
	systemLanguage: string = navigator.language,
): ResolvedLanguage {
	if (preference !== "auto") return preference;
	return /^ko(?:-|$)/i.test(systemLanguage) ? "ko" : "en";
}

export function scrollSensitivity(speed: ScrollSpeed): number {
	return SCROLL_SENSITIVITIES[speed];
}

function parseSettingsPreferences(value: unknown): SettingsPreferences | null {
	if (
		typeof value !== "object" ||
		value === null ||
		!("language" in value) ||
		!("notifications" in value) ||
		!("fontSize" in value) ||
		!("scrollSpeed" in value) ||
		!isLanguagePreference(value.language) ||
		!isNotificationPreference(value.notifications) ||
		!isTerminalFontSize(value.fontSize) ||
		!isScrollSpeed(value.scrollSpeed)
	) {
		return null;
	}

	// The switches arrived after the first records were written. An absent key
	// is its default; a present non-boolean is a broken record, like any other
	// wrong value. Requiring the key would null every installed phone's record
	// on the update that added it and reset language, font and scroll speed.
	const haptics = optionalBoolean(value, "haptics", DEFAULT_SETTINGS_PREFERENCES.haptics);
	const approvalBiometric = optionalBoolean(
		value,
		"approvalBiometric",
		DEFAULT_SETTINGS_PREFERENCES.approvalBiometric,
	);
	const alertDetails = optionalBoolean(
		value,
		"alertDetails",
		DEFAULT_SETTINGS_PREFERENCES.alertDetails,
	);
	if (haptics === null || approvalBiometric === null || alertDetails === null) return null;

	return {
		language: value.language,
		notifications: value.notifications,
		fontSize: value.fontSize,
		scrollSpeed: value.scrollSpeed,
		haptics,
		approvalBiometric: approvalBiometric || !savedSinceAskingByDefault(value),
		alertDetails,
	};
}

function savedSinceAskingByDefault(record: object): boolean {
	return "version" in record && typeof record.version === "number" && record.version >= SETTINGS_VERSION;
}

function optionalBoolean(record: object, key: string, fallback: boolean): boolean | null {
	if (!(key in record)) return fallback;
	const value: unknown = (record as Record<string, unknown>)[key];
	return typeof value === "boolean" ? value : null;
}

function isLanguagePreference(value: unknown): value is LanguagePreference {
	return value === "auto" || value === "ko" || value === "en";
}

function isNotificationPreference(
	value: unknown,
): value is NotificationPreference {
	return value === "all" || value === "approvals" || value === "off";
}

function isTerminalFontSize(value: unknown): value is TerminalFontSize {
	return (
		value === 11 || value === 12 || value === 13 || value === 14 || value === 15
	);
}

function isScrollSpeed(value: unknown): value is ScrollSpeed {
	return value === "slow" || value === "normal" || value === "fast";
}
