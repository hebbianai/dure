/**
 * A user-picked theme file, read natively with a byte cap, decoded into a
 * validated ThemeDefinition. The cap is the size guard: untrusted JSON is cut
 * before parsing, and a file over it never crosses IPC in full.
 */
import { t } from "@/lib/i18n";
import type { FileContent } from "@/lib/ipc/files";
import { parseThemeDefinition } from "@/lib/theme/themeDefinition";

/** A valid theme with all 20 slots and UI overrides is a few KB. */
export const MAX_THEME_FILE_BYTES = 64 * 1024;

/** Decodes a read capped at MAX_THEME_FILE_BYTES, or `null` when the read
 * failed. Errors are translated one-line reasons the settings UI shows. */
export function parseThemeFile(
	file: Pick<FileContent, "kind" | "content" | "truncated"> | null,
): ReturnType<typeof parseThemeDefinition> {
	if (file?.truncated) {
		return { error: t("settings.appearance.scheme.import.tooLarge") };
	}
	// Non-text kinds carry base64, never the JSON the user wrote.
	if (file?.kind !== "text" || file.content.length === 0) {
		return {
			error: t("settings.appearance.scheme.import.readFailedCheckPath"),
		};
	}
	let json: unknown;
	try {
		json = JSON.parse(file.content);
	} catch {
		return { error: t("settings.appearance.scheme.import.parseFailed") };
	}
	return parseThemeDefinition(json);
}
