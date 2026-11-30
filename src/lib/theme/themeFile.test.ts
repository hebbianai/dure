import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { DARK_TERMINAL_PALETTE } from "@/lib/theme/terminalTheme";
import { parseThemeFile } from "./themeFile";

const THEME_JSON = JSON.stringify({
	id: "my-custom",
	name: "My Custom",
	appearance: "dark",
	terminal: DARK_TERMINAL_PALETTE,
});

const textFile = (content: string, truncated = false) => ({
	kind: "text" as const,
	content,
	truncated,
});

describe("parseThemeFile", () => {
	it("decodes a complete text read into a validated theme", () => {
		const parsed = parseThemeFile(textFile(THEME_JSON));
		expect(parsed.error).toBeUndefined();
		expect(parsed.theme?.id).toBe("my-custom");
	});

	it("rejects a truncated read even when its prefix is valid JSON", () => {
		expect(parseThemeFile(textFile(THEME_JSON, true))).toEqual({
			error: t("settings.appearance.scheme.import.tooLarge"),
		});
	});

	it("rejects failed reads, non-text kinds and empty files as unreadable", () => {
		const unreadable = {
			error: t("settings.appearance.scheme.import.readFailedCheckPath"),
		};
		expect(parseThemeFile(null)).toEqual(unreadable);
		expect(
			parseThemeFile({
				kind: "binary",
				content: btoa(THEME_JSON),
				truncated: false,
			}),
		).toEqual(unreadable);
		expect(parseThemeFile(textFile(""))).toEqual(unreadable);
	});

	it("rejects malformed JSON before schema validation", () => {
		expect(parseThemeFile(textFile("{ not json"))).toEqual({
			error: t("settings.appearance.scheme.import.parseFailed"),
		});
	});

	it("passes schema failures through from the theme definition validator", () => {
		const parsed = parseThemeFile(
			textFile(JSON.stringify({ id: "x", name: "X" })),
		);
		expect(parsed).toEqual({ error: t("theme.validation.invalidAppearance") });
	});
});
