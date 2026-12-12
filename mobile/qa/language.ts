import {
	loadSettingsPreferences,
	resolveSettingsLanguage,
	saveSettingsPreferences,
} from "../src/settingsPreferences";

/** `&lang=en|ko` saves the phone's language before a QA page draws. Either
 *  way `<html lang>` then follows the saved language, as app.ts sets it, so
 *  the page wraps text the way the app does (Korean keep-all, #1521). */
export function applyQaLanguage(query: URLSearchParams) {
	const language = query.get("lang");
	if (language === "en" || language === "ko")
		saveSettingsPreferences({ ...loadSettingsPreferences(), language });
	document.documentElement.lang = resolveSettingsLanguage(
		loadSettingsPreferences().language,
	);
}
