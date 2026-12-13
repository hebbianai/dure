/** Every language the app speaks: its id and its own name for itself, which is
 *  never translated. `Lang`, the Settings picker and the reader of a saved
 *  choice (lib/i18n) all come from this list, so a language added here is
 *  offered, kept and required to have a catalog.
 *
 *  The order is the picker's: English, Chinese, then the rest, led by how many
 *  people read them and not by the language the app was written in (user
 *  decision 2026-07-30). */
export const LANGUAGES = [
	{ id: "en", name: "English" },
	{ id: "zh", name: "中文" },
	{ id: "ko", name: "한국어" },
	{ id: "ja", name: "日本語" },
	{ id: "es", name: "Español" },
	{ id: "fr", name: "Français" },
	{ id: "pt", name: "Português" },
] as const;
