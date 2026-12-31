// Tiny (<= 6 bytes) localStorage hint for `bootSplash.ts` so cold starts pick
// the right light/dark appearance synchronously before the app bundle or native
// SQLite store loads, while staying far below WebKit's 1 KB WAL-lock threshold.
export const BOOT_THEME_STORAGE_KEY = "dure-boot-theme";

type BootThemeHint = "dark" | "light" | "system";

function normalizeBootThemeHint(value: unknown): BootThemeHint {
	if (value === "light") return "light";
	if (value === "system") return "system";
	return "dark";
}

export function writeBootThemeHint(
	theme: unknown,
	storage: Pick<Storage, "getItem" | "setItem"> | undefined = defaultBrowserLocalStorage(),
): void {
	if (!storage) return;
	const next = normalizeBootThemeHint(theme);
	try {
		if (storage.getItem(BOOT_THEME_STORAGE_KEY) === next) return;
		storage.setItem(BOOT_THEME_STORAGE_KEY, next);
	} catch {
		// Best-effort boot hint only.
	}
}

function defaultBrowserLocalStorage(): Storage | undefined {
	try {
		return typeof window !== "undefined" && window.localStorage
			? window.localStorage
			: undefined;
	} catch {
		return undefined;
	}
}
