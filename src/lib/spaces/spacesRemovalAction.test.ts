import { expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { paneRemovalLabel, paneRemovalQuestion } from "./spacesRemovalAction";

it("distinguishes closing views from stopping terminal programs", () => {
	expect(paneRemovalLabel(1, 0)).toBe(t("common.closePane"));
	expect(paneRemovalLabel(1, 1)).toBe(t("spaces.actions.endTerminal"));
	expect(paneRemovalLabel(4, 0)).toBe(t("spaces.actions.closePanes", { n: 4 }));
	expect(paneRemovalLabel(3, 3)).toBe(
		t("spaces.actions.endTerminals", { n: 3 }),
	);
	expect(paneRemovalLabel(3, 2)).toBe(
		t("spaces.actions.closePanes", { n: 3 }),
	);
});

it("says which programs stop when a mixed selection closes", () => {
	const one = paneRemovalQuestion(3, 1, 1);
	expect(one).toBe(
		[
			t("spaces.actions.confirmClosePanes", { n: 3 }),
			t("spaces.actions.terminalsStop.one"),
			t("spaces.actions.agentsContinue"),
		].join(" "),
	);
	expect(paneRemovalQuestion(4, 2, 0)).toContain(
		t("spaces.actions.terminalsStop.other", { n: 2 }),
	);
	expect(paneRemovalQuestion(2, 2, 0)).toContain(
		t("spaces.actions.terminalWarning"),
	);
});

it("names panes consistently in Korean and uses a short English search", async () => {
	const { spaces } = await import("@/locales/ko/spaces");
	const { spacesEnglishTranslations } = await import("@/locales/en/spaces");
	expect(spaces["spaces.pane.searchPlaceholder"]).toBe("pane 검색");
	expect(spacesEnglishTranslations["spaces.pane.searchPlaceholder"]).toBe(
		"Search panes",
	);
	expect(Object.values(spaces).join(" ")).not.toContain("창");
	expect(spaces["spaces.actions.closePanes"]).toContain("pane");
});
