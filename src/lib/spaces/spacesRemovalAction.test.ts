import { expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { paneRemovalLabel } from "./spacesRemovalAction";

it("distinguishes closing views from stopping terminal programs", () => {
	expect(paneRemovalLabel(1, 0)).toBe(t("common.closePane"));
	expect(paneRemovalLabel(1, 1)).toBe(t("spaces.actions.endTerminal"));
	expect(paneRemovalLabel(4, 0)).toBe(t("spaces.actions.closePanes", { n: 4 }));
	expect(paneRemovalLabel(3, 3)).toBe(
		t("spaces.actions.endTerminals", { n: 3 }),
	);
	expect(paneRemovalLabel(3, 2)).toBe(
		t("spaces.actions.closeMixed", { panes: 1, terminals: 2 }),
	);
});
